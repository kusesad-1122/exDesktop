//! Standalone loopback proxy. Secrets live only in the private configuration.
use exd_core::AppConfig;
use exd_tgws::{Gateway, Proxy, Secret};
use std::{
    env,
    error::Error,
    fs,
    io::{self, Write},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let root = exd_core::data_dir()?;
    let mut app = AppConfig::load(&root)?;
    let mut config = app.settings.proxy.clone();
    let mut args = env::args().skip(1);
    let mut once = false;
    let mut gateway = Gateway::default();
    let mut custom_dc = false;
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or("missing option value");
        match flag.as_str() {
            "--once" => once = true,
            "--port" => config.port = value()?.parse()?,
            "--pool-size" => config.pool_size = value()?.parse()?,
            "--dc-ip" => {
                let entry = value()?;
                let (dc, ip) = entry.split_once(':').ok_or("expected DC:IP")?;
                if !custom_dc {
                    config.dc_ip.clear();
                    custom_dc = true;
                }
                config.dc_ip.insert(dc.parse()?, ip.parse()?);
            }
            "--cfproxy-domain" => config.cfproxy_domain = Some(value()?),
            "--cfproxy-worker-domain" => config.cfproxy_worker_domain = Some(value()?),
            "--fake-tls-domain" => config.fake_tls_domain = Some(value()?),
            "--upstream-port" => gateway.port = Some(value()?.parse()?),
            "--ca-der" => gateway.root = Some(fs::read(value()?)?),
            "--help" => {
                println!(
                    "exd-tgws [--once] [--port N] [--pool-size 0..64] [--dc-ip DC:IP] [--fake-tls-domain HOST] [--cfproxy-domain BASE] [--cfproxy-worker-domain HOST] [--upstream-port N] [--ca-der PATH]"
                );
                return Ok(());
            }
            _ => return Err("unknown proxy argument".into()),
        }
    }
    let key = match &app.credentials.proxy_secret {
        Some(hex) => Secret::parse(hex)?,
        None => Secret::generate()?,
    };
    let port = config.port;
    let proxy = Proxy::bind(config, key.clone(), gateway).await?;
    let actual = proxy.address()?;
    if app.credentials.proxy_secret.is_none()
        || (port == app.settings.proxy.port && port != actual.port())
    {
        app.credentials.proxy_secret = Some(key.expose_hex());
        if port == app.settings.proxy.port {
            app.settings.proxy.port = actual.port();
        }
        app.save(&root)?;
    }
    println!("listening {actual}");
    io::stdout().flush()?;
    let stats = if once {
        proxy.run_once().await?
    } else {
        proxy
            .run(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?
    };
    println!("{stats:?}");
    if once && stats.failed + stats.rejected > 0 {
        return Err("proxy session failed".into());
    }
    Ok(())
}
