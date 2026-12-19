use std::process::ExitStatus;

use eyre::Context;
use tokio::process::Command;
use tracing::info;

pub async fn run_httpd(port: u16, web_root: &str) -> eyre::Result<ExitStatus> {
    let mut httpd = Command::new("busybox")
        .args(["httpd", "-f", "-p", &port.to_string(), "-h", web_root])
        .kill_on_drop(true)
        .spawn()
        .wrap_err("failed to start httpd")?;

    info!("Serving {web_root} on port {port}");

    Ok(httpd.wait().await?)
}
