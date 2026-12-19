use std::path::Path;
use std::time::Duration;

use eyre::{Context, bail};
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tracing::{error, info};

use crate::fdroid;

const UPDATE_DELAY: Duration = Duration::from_secs(5);

pub async fn watch_apks(dir: &Path) -> eyre::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel();

    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if event.as_ref().map_or(true, is_apk_change) {
            let _ = tx.send(event);
        }
    })?;

    watcher
        .watch(dir, RecursiveMode::NonRecursive)
        .wrap_err_with(|| format!("failed to watch {}", dir.display()))?;

    info!("Watching {} for APK changes", dir.display());

    update_repo().await?;

    while let Some(event) = rx.recv().await {
        event?;
        while let Ok(Some(event)) = timeout(UPDATE_DELAY, rx.recv()).await {
            event?;
        }
        update_repo().await?;
    }

    bail!("APK watcher stopped unexpectedly")
}

fn is_apk_change(event: &Event) -> bool {
    // Set when the OS dropped events, so an APK change may have been missed
    if event.need_rescan() {
        return true;
    }

    // `fdroid update` reads the APKs, so reacting to access events would cause an update loop
    let is_change = !matches!(
        event.kind,
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_))
    );

    is_change
        && event
            .paths
            .iter()
            .any(|path| path.extension().is_some_and(|ext| ext == "apk"))
}

async fn update_repo() -> eyre::Result<()> {
    info!("Running fdroid update");

    let status = fdroid::exec(&["update", "-c"]).await?;
    if !status.success() {
        error!("fdroid update failed: {status}");
    }

    Ok(())
}
