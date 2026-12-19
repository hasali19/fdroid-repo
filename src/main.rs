use std::io::{self, IsTerminal};
use std::path::Path;

use eyre::bail;
use tokio::signal::unix::{SignalKind, signal};
use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::fdroid::setup_repo;
use crate::httpd::run_httpd;
use crate::watcher::watch_apks;

mod fdroid;
mod httpd;
mod watcher;

const FDROID_DIR: &str = "/fdroid";

#[tokio::main(flavor = "current_thread")]
async fn main() -> eyre::Result<()> {
    color_eyre::install()?;
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_ansi(io::stdout().is_terminal())
        .init();

    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;

    tokio::select! {
        _ = sigterm.recv() => info!("Received SIGTERM, stopping"),
        _ = sigint.recv() => info!("Received SIGINT, stopping"),
        result = run(Path::new(FDROID_DIR)) => result?,
    }

    Ok(())
}

async fn run(fdroid_dir: &Path) -> eyre::Result<()> {
    setup_repo(&fdroid_dir.join("config.yml")).await?;

    let repo_dir = fdroid_dir.join("repo");
    tokio::select! {
        status = run_httpd(8080, "/srv/www") => bail!("httpd exited unexpectedly: {}", status?),
        result = watch_apks(&repo_dir) => result,
    }
}
