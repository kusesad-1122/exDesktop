//! Desktop platform bindings for previously authorized plugin operations.
use std::sync::Mutex;

use exd_plugins::{
    ChatMutation, HostAdapter, HostContext, HostFailure, HostFuture, HostOperation, HostOutcome,
    PluginHttps, plugin_file,
};
use exd_proto::Command;
use exd_ui::bridge::{HostChatRequest, HostUiAction, HostUiReply, Update};
use tokio::sync::{mpsc, oneshot};

enum Surface {
    Desktop(mpsc::Sender<Update>),
    Fixture(Mutex<Option<String>>),
}

pub(crate) struct DesktopHostAdapter {
    https: Option<PluginHttps>,
    surface: Surface,
    chat: mpsc::Sender<HostChatRequest>,
}

impl DesktopHostAdapter {
    pub(crate) fn live(
        output: mpsc::Sender<Update>,
        chat: mpsc::Sender<HostChatRequest>,
    ) -> std::io::Result<Self> {
        let https = PluginHttps::new()
            .map_err(|_| std::io::Error::other("plugin TLS initialization failed"))?;
        Ok(Self {
            https: Some(https),
            surface: Surface::Desktop(output),
            chat,
        })
    }

    pub(crate) fn fixture(chat: mpsc::Sender<HostChatRequest>) -> Self {
        Self {
            https: None,
            surface: Surface::Fixture(Mutex::default()),
            chat,
        }
    }

    async fn window(&self, context: HostContext, action: HostUiAction) -> HostOutcome {
        match &self.surface {
            Surface::Desktop(out) => {
                let (reply, result) = oneshot::channel();
                out.try_send(Update::HostUi(context, action, HostUiReply::new(reply)))
                    .map_err(|_| HostFailure::Failed)?;
                result.await.map_err(|_| HostFailure::Failed)?
            }
            Surface::Fixture(clipboard) => {
                let mut clipboard = clipboard.lock().map_err(|_| HostFailure::Failed)?;
                match action {
                    HostUiAction::ReadClipboard => Ok(clipboard.clone()),
                    HostUiAction::WriteClipboard(text) => {
                        *clipboard = Some(text);
                        Ok(None)
                    }
                    HostUiAction::ConfirmLink(_) => Ok(None),
                }
            }
        }
    }

    async fn chat(&self, context: HostContext, mutation: ChatMutation) -> HostOutcome {
        let (reply, result) = oneshot::channel();
        self.chat
            .try_send(HostChatRequest {
                context,
                mutation,
                reply,
            })
            .map_err(|_| HostFailure::Failed)?;
        result.await.map_err(|_| HostFailure::Failed)?
    }
}

impl HostAdapter for DesktopHostAdapter {
    fn execute(&self, context: HostContext, operation: HostOperation) -> HostFuture<'_> {
        Box::pin(async move {
            if !context.is_current() {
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
                    let https = self.https.as_ref().ok_or(HostFailure::NetworkDestination)?;
                    https
                        .request(&context, &url, post.as_deref(), &headers)
                        .await
                }
                HostOperation::ClipboardRead => {
                    self.window(context, HostUiAction::ReadClipboard).await
                }
                HostOperation::ClipboardWrite(text) => {
                    self.window(context, HostUiAction::WriteClipboard(text))
                        .await
                }
                HostOperation::OpenLink(url) => {
                    self.window(context, HostUiAction::ConfirmLink(url)).await
                }
                HostOperation::Chat(mutation) => self.chat(context, mutation).await,
            }
        })
    }
}

pub(crate) fn command(context: &HostContext, mutation: ChatMutation) -> Command {
    match mutation {
        ChatMutation::Send(text) => Command::SendText(text),
        ChatMutation::Edit { message, text } => Command::EditText {
            chat: context.chat,
            message,
            body: text,
        },
        ChatMutation::Delete(message) => Command::DeleteLocalMessage {
            chat: context.chat,
            message,
        },
    }
}
