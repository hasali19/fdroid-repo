use std::process::ExitStatus;

use eyre::Context;
use tokio::process::Command;

use crate::FDROID_DIR;

pub use setup::{RepoConfig, setup_repo};

mod setup;

pub async fn exec(args: &[&str]) -> eyre::Result<ExitStatus> {
    Command::new("fdroid")
        .args(args)
        .current_dir(FDROID_DIR)
        .kill_on_drop(true)
        .status()
        .await
        .wrap_err("failed to run fdroid")
}
