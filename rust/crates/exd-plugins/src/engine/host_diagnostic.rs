//! End-to-end diagnostics using a disposable filesystem, SQLite and loopback TLS.
use std::{sync::Mutex, time::Duration};

use exd_store::{Account, Deletion, Snapshot};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, crypto::aws_lc_rs, pki_types::PrivatePkcs8KeyDer},
};

use super::*;
use crate::{ChatMutation, HostFuture, HostOperation, PluginHttps, plugin_file};

type Diagnostic<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const ID: &str = "diagnostic-authorized";
const DOMAIN: &str = "host-check.example.invalid";
const SECRET: &str = "session_key=synthetic-host-fixture-only";

struct Adapter {
    https: PluginHttps,
    clipboard: Mutex<Option<String>>,
    links: Mutex<Vec<String>>,
    chat: Account,
}

impl HostAdapter for Adapter {
    fn execute(&self, context: HostContext, operation: HostOperation) -> HostFuture<'_> {
        Box::pin(async move {
            if !context.is_current() || context.account != 1 || context.chat != 42 {
                return Err(HostFailure::StaleContext);
            }
            match operation {
                HostOperation::File {
                    root,
                    protected,
                    relative,
                    write,
                } => plugin_file(context, root, protected, relative, write).await,
                HostOperation::Https { url, post, headers } => {
                    self.https
                        .request(&context, &url, post.as_deref(), &headers)
                        .await
                }
                HostOperation::ClipboardRead => Ok(self
                    .clipboard
                    .lock()
                    .map_err(|_| HostFailure::Failed)?
                    .clone()),
                HostOperation::ClipboardWrite(text) => {
                    *self.clipboard.lock().map_err(|_| HostFailure::Failed)? = Some(text);
                    Ok(None)
                }
                HostOperation::OpenLink(url) => {
                    self.links
                        .lock()
                        .map_err(|_| HostFailure::Failed)?
                        .push(url);
                    Ok(None)
                }
                HostOperation::Chat(operation) => {
                    let changed = match operation {
                        ChatMutation::Send(send) if send.chat_id == context.chat => {
                            self.chat
                                .archive(context.chat, 1, snapshot(100, send.text))
                                .await
                        }
                        ChatMutation::Edit { message, text }
                            if context.message == Some(message) =>
                        {
                            self.chat
                                .edit(context.chat, message, snapshot(101, text))
                                .await
                        }
                        ChatMutation::Delete(message) if context.message == Some(message) => self
                            .chat
                            .mark_deleted(context.chat, vec![message], Deletion::Single, 102)
                            .await
                            .map(|count| count == 1),
                        _ => return Err(HostFailure::StaleContext),
                    }
                    .map_err(|_| HostFailure::Failed)?;
                    if !changed {
                        return Err(HostFailure::Failed);
                    }
                    Ok(None)
                }
            }
        })
    }
}

fn snapshot(at: i64, body: String) -> Snapshot {
    Snapshot {
        at,
        body,
        media: None,
    }
}

async fn serve(listener: TcpListener, acceptor: TlsAcceptor) -> std::io::Result<()> {
    for (method, path, expected, response) in [
        (
            "GET",
            "/get",
            "",
            "HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\nloopback text",
        ),
        (
            "POST",
            "/post",
            "ordinary body",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nPOST\r\n0\r\n\r\n",
        ),
        (
            "GET",
            "/redirect",
            "",
            "HTTP/1.1 302 Found\r\nLocation: https://outside.example.invalid/\r\nContent-Length: 0\r\n\r\n",
        ),
    ] {
        let (socket, _) = listener.accept().await?;
        let mut stream = BufReader::new(acceptor.accept(socket).await?);
        let mut first = String::new();
        stream.read_line(&mut first).await?;
        if first.trim_end() != format!("{method} {path} HTTP/1.1") {
            return Err(std::io::Error::other("unexpected diagnostic TLS request"));
        }
        let mut length = 0;
        loop {
            let mut header = String::new();
            if stream.read_line(&mut header).await? == 0 || header == "\r\n" {
                break;
            }
            if let Some(value) = header.strip_prefix("Content-Length: ") {
                length = value
                    .trim()
                    .parse::<usize>()
                    .map_err(std::io::Error::other)?;
            }
        }
        if length != expected.len() {
            return Err(std::io::Error::other(
                "unexpected diagnostic content length",
            ));
        }
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await?;
        if body != expected.as_bytes() {
            return Err(std::io::Error::other("unexpected diagnostic content"));
        }
        stream.get_mut().write_all(response.as_bytes()).await?;
        stream.get_mut().shutdown().await?;
    }
    Ok(())
}

struct Check<'a> {
    engine: &'a mut PluginEngine,
    context: HostContext,
}

impl Check<'_> {
    async fn invoke(
        &mut self,
        permission: Permission,
        target: &str,
        payload: &[&str],
        expected: (&str, &str),
        asynchronous: bool,
    ) -> Diagnostic<Value> {
        let before = self
            .engine
            .audit_filtered(Some(ID.into()), None)
            .await?
            .len();
        self.engine.set_host_context(Some(self.context.clone()));
        let call = json!({"permission":permission.key(),"target":target,"payload":payload});
        self.engine.invoke(ID, "on_command", &call).await?;
        self.engine.set_host_context(None);
        if asynchronous {
            let completion = timeout(Duration::from_secs(11), self.engine.next_host_completion())
                .await?
                .ok_or("missing asynchronous host completion")?;
            self.engine.finish_host_completion(completion).await?;
        } else if !self.engine.host_tasks.is_empty() {
            return Err("a denied request entered the execution queue".into());
        }
        let audits = self.engine.audit_filtered(Some(ID.into()), None).await?;
        let entry = audits.first().ok_or("missing authorization audit")?;
        if audits.len() <= before
            || entry.action != permission.key()
            || entry.decision != expected.0
            || entry.target_summary != expected.1
        {
            return Err(format!(
                "unexpected authorization audit for {}: {} {}",
                permission.key(),
                entry.decision,
                entry.target_summary
            )
            .into());
        }
        let result = self.engine.invoke(ID, "check_result", &Value::Null).await?;
        if asynchronous && result["same_request"] != true {
            return Err("host result ID did not match the synchronous Lua request".into());
        }
        Ok(result["outcome"].clone())
    }

    async fn allow(
        &mut self,
        permission: Permission,
        target: &str,
        payload: &[&str],
        text: Option<&str>,
    ) -> Diagnostic<()> {
        let actual = self
            .invoke(
                permission,
                target,
                payload,
                ("allowed", "host_completed"),
                true,
            )
            .await?;
        if actual["ok"] != true || actual["value"].as_str() != text {
            return Err(format!("unexpected safe result from {}", permission.key()).into());
        }
        Ok(())
    }

    async fn deny(
        &mut self,
        permission: Permission,
        target: &str,
        payload: &[&str],
        audit: (&str, &str),
    ) -> Diagnostic<()> {
        self.invoke(permission, target, payload, audit, false)
            .await?;
        Ok(())
    }
}

pub(super) async fn run(
    engine: &mut PluginEngine,
    store: &Store,
) -> Diagnostic<Vec<PluginAuditEntry>> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let address = listener.local_addr()?;
    let ca_key = rcgen::KeyPair::generate()?;
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    let ca = ca_params.self_signed(&ca_key)?;
    let leaf_key = rcgen::KeyPair::generate()?;
    let mut leaf_params = rcgen::CertificateParams::new(vec![DOMAIN.into()])?;
    leaf_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, DOMAIN);
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let cert = leaf_params.signed_by(&leaf_key, &ca, &ca_key)?;
    let key = PrivatePkcs8KeyDer::from(leaf_key.serialize_der());
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key.into())?;
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let server = tokio::spawn(timeout(Duration::from_secs(15), async move {
        let (wrong_name, _) = listener.accept().await?;
        if acceptor.accept(wrong_name).await.is_ok() {
            return Err(std::io::Error::other("wrong TLS name was accepted"));
        }
        serve(listener, acceptor).await
    }));
    let wrong = "name-mismatch.example.invalid";
    let mismatch = PluginHttps::diagnostic(wrong.into(), address, ca.der().to_vec())
        .map_err(|_| "diagnostic HTTPS configuration failed")?;
    let wrong_url = url::Url::parse(&format!("https://{wrong}:{}/get", address.port()))?;
    if mismatch
        .request(&HostContext::new(1, 42, None, None), &wrong_url, None, &[])
        .await
        != Err(HostFailure::Failed)
    {
        return Err("loopback TLS certificate verification did not reject a different name".into());
    }
    let directory = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let chat = store
        .account(
            1,
            "local diagnostic".into(),
            directory.path().join("test-chat").display().to_string(),
        )
        .await?;
    let adapter = Arc::new(Adapter {
        https: PluginHttps::diagnostic(DOMAIN.into(), address, ca.der().to_vec())
            .map_err(|_| "diagnostic HTTPS configuration failed")?,
        clipboard: Mutex::default(),
        links: Mutex::default(),
        chat: chat.clone(),
    });
    engine.set_host_adapter(adapter.clone());

    let source = r#"-- @id diagnostic-authorized
-- @name Authorized host diagnostic
-- @permissions Network, Files, ClipboardRead, ClipboardWrite, OpenLink, SendMessage, EditDeleteMessage
-- @domains host-check.example.invalid
local requested, completed, outcome
function on_command(ctx)
    local _, _, id = exd.request(ctx.permission, ctx.target, ctx.payload)
    requested = id
end
function on_host_result(id, data)
    completed, outcome = id, data
end
function check_result()
    return {same_request = requested == completed, outcome = outcome}
end
"#;
    let (manifest, source_code) = parse_plugin_package(source)?;
    let preview = InstallPreview {
        manifest,
        guard: PluginGuard::scan(&source_code),
        source_code,
        file_name: "host-roundtrip.lua".into(),
    };
    engine.install(preview, Vec::new()).await?;
    use Permission::{
        ClipboardRead, ClipboardWrite, EditDeleteMessage, Files, Network, OpenLink, SendMessage,
    };
    for (permission, scope, grant) in [
        (
            Files,
            directory.path().to_str().ok_or("non-UTF8 fixture path")?,
            PermissionGrant::AllowAlways,
        ),
        (Network, DOMAIN, PermissionGrant::AllowAlways),
        (ClipboardRead, "", PermissionGrant::AllowAlways),
        (ClipboardWrite, "", PermissionGrant::AllowAlways),
        (OpenLink, "", PermissionGrant::AllowAlways),
        (SendMessage, "", PermissionGrant::AllowOnce),
        (EditDeleteMessage, "", PermissionGrant::AllowOnce),
    ] {
        engine.set_permission(ID, permission, scope, grant).await?;
    }
    let mut check = Check {
        engine,
        context: HostContext::new(1, 42, None, Some(1)),
    };

    check
        .allow(Files, "note.txt", &["write", "bounded file"], None)
        .await?;
    check
        .allow(Files, "note.txt", &["read"], Some("bounded file"))
        .await?;
    assert_eq!(
        std::fs::read_to_string(directory.path().join("note.txt"))?,
        "bounded file"
    );
    check
        .deny(
            Files,
            "note.txt",
            &["write", SECRET],
            ("blocked_secret", "payload_redacted"),
        )
        .await?;
    check
        .deny(
            Files,
            "../note.txt",
            &["read"],
            ("blocked", "file_boundary"),
        )
        .await?;
    #[cfg(unix)]
    {
        let outside_file = outside.path().join("note.txt");
        std::fs::write(&outside_file, "outside fixture sentinel")?;
        std::os::unix::fs::symlink(&outside_file, directory.path().join("linked.txt"))?;
        check
            .invoke(
                Files,
                "linked.txt",
                &["read"],
                ("blocked", "file_boundary"),
                true,
            )
            .await?;
        check
            .invoke(
                Files,
                "linked.txt",
                &["write", "safe text"],
                ("blocked", "file_boundary"),
                true,
            )
            .await?;
        assert_eq!(
            std::fs::read_to_string(outside_file)?,
            "outside fixture sentinel"
        );
    }
    std::fs::write(directory.path().join("secret.txt"), SECRET)?;
    let rejected = check
        .invoke(
            Files,
            "secret.txt",
            &["read"],
            ("blocked_secret", "payload_redacted"),
            true,
        )
        .await?;
    assert_eq!(rejected, json!({"ok":false,"status":"payload_redacted"}));
    println!(
        "VERIFIED authorized Files: write/read callback, symbolic links and traversal denied, content DLP both directions"
    );

    let base = format!("https://{DOMAIN}:{}", address.port());
    check
        .allow(
            Network,
            &format!("{base}/get"),
            &["GET"],
            Some("loopback text"),
        )
        .await?;
    check
        .allow(
            Network,
            &format!("{base}/post"),
            &["POST", "ordinary body", "Content-Type: text/plain"],
            Some("POST"),
        )
        .await?;
    check
        .invoke(
            Network,
            &format!("{base}/redirect"),
            &[],
            ("blocked", "network_destination"),
            true,
        )
        .await?;
    check
        .deny(
            Network,
            "https://other.example.invalid",
            &[],
            ("denied", "network_not_declared"),
        )
        .await?;
    check
        .deny(
            Network,
            "https://localhost",
            &[],
            ("blocked", "network_destination"),
        )
        .await?;
    check
        .deny(
            Network,
            &format!("{base}/get?{SECRET}"),
            &["GET"],
            ("blocked_secret", "payload_redacted"),
        )
        .await?;
    check
        .deny(
            Network,
            &format!("{base}/get"),
            &["GET", &format!("X-Sample: {SECRET}")],
            ("blocked_secret", "payload_redacted"),
        )
        .await?;
    check
        .deny(
            Network,
            &format!("{base}/post"),
            &["POST", SECRET],
            ("blocked_secret", "payload_redacted"),
        )
        .await?;
    server.await???;
    println!(
        "VERIFIED authorized Network: verified loopback TLS GET/POST, callback, certificate name mismatch and undeclared/local/redirect targets denied, URL/header/body DLP"
    );

    check
        .allow(ClipboardWrite, "clipboard", &["ordinary clipboard"], None)
        .await?;
    check
        .allow(ClipboardRead, "clipboard", &[], Some("ordinary clipboard"))
        .await?;
    check
        .deny(
            ClipboardWrite,
            "clipboard",
            &[SECRET],
            ("blocked_secret", "payload_redacted"),
        )
        .await?;
    assert_eq!(
        adapter
            .clipboard
            .lock()
            .map_err(|_| "clipboard lock")?
            .as_deref(),
        Some("ordinary clipboard")
    );
    *adapter.clipboard.lock().map_err(|_| "clipboard lock")? = Some(SECRET.into());
    let rejected = check
        .invoke(
            ClipboardRead,
            "clipboard",
            &[],
            ("blocked_secret", "payload_redacted"),
            true,
        )
        .await?;
    assert_eq!(rejected, json!({"ok":false,"status":"payload_redacted"}));
    println!(
        "VERIFIED authorized Clipboard: isolated memory write/read, sensitive input/output denied"
    );

    check
        .allow(OpenLink, "https://example.invalid/help", &[], None)
        .await?;
    check
        .deny(
            OpenLink,
            "https://example.invalid/help",
            &["https://mismatch.invalid"],
            ("blocked", "link_destination"),
        )
        .await?;
    check
        .deny(
            OpenLink,
            "http://example.invalid/help",
            &[],
            ("blocked", "link_destination"),
        )
        .await?;
    check
        .deny(
            OpenLink,
            &format!("https://example.invalid/?{SECRET}"),
            &[],
            ("blocked_secret", "payload_redacted"),
        )
        .await?;
    assert_eq!(
        *adapter.links.lock().map_err(|_| "link lock")?,
        ["https://example.invalid/help"]
    );
    println!(
        "VERIFIED authorized OpenLink: only the inspected HTTPS link entered the confirmation interface"
    );

    check
        .allow(SendMessage, "current", &["fixture message"], None)
        .await?;
    check
        .deny(
            SendMessage,
            "current",
            &["second send"],
            ("denied", "permission_required"),
        )
        .await?;
    check
        .allow(EditDeleteMessage, "edit", &["fixture edited"], None)
        .await?;
    check
        .deny(
            EditDeleteMessage,
            "delete",
            &[],
            ("denied", "permission_required"),
        )
        .await?;
    check
        .engine
        .set_permission(ID, EditDeleteMessage, "", PermissionGrant::AllowOnce)
        .await?;
    check.allow(EditDeleteMessage, "delete", &[], None).await?;
    check
        .deny(
            EditDeleteMessage,
            "delete",
            &[],
            ("denied", "permission_required"),
        )
        .await?;
    let archived = chat.message(42, 1).await?.ok_or("missing sent archive")?;
    assert_eq!(archived.snapshot.body, "fixture edited");
    assert_eq!(archived.deleted, Some((102, Deletion::Single)));
    assert_eq!(chat.edits(42, 1).await?[0].body, "fixture message");
    let grants = store.list_plugin_permissions(Some(ID.into())).await?;
    assert_eq!(
        grants
            .iter()
            .filter(
                |row| matches!(row.permission.as_str(), "SendMessage" | "EditDeleteMessage")
                    && row.decision == "deny"
            )
            .count(),
        2
    );
    println!(
        "VERIFIED authorized Session: send/edit/delete reached the isolated archive, repeated AllowOnce denied"
    );

    let entries = check.engine.audit_filtered(Some(ID.into()), None).await?;
    if entries.iter().any(|entry| {
        [
            &entry.plugin_id,
            &entry.action,
            &entry.decision,
            &entry.target_summary,
        ]
        .iter()
        .any(|s| s.contains(SECRET))
    }) {
        return Err("diagnostic audit exposed a sensitive sample".into());
    }
    Ok(entries)
}
