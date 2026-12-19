use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

use eyre::{Context, bail};
use serde::de::Error;
use serde::{Deserialize, Deserializer};
use tracing::info;

use self::client::GithubClient;
use self::downloader::Downloader;
use self::poller::Poller;
use self::queue::ReleaseQueue;
use self::repo::RepoId;

mod client;
mod downloader;
mod feed;
mod poller;
mod queue;
mod repo;

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(15 * 60);
const MIN_POLL_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    repos: BTreeSet<RepoId>,
    #[serde(
        rename = "poll_interval_secs",
        deserialize_with = "deserialize_poll_interval"
    )]
    poll_interval: Duration,
    token: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repos: BTreeSet::new(),
            poll_interval: DEFAULT_POLL_INTERVAL,
            token: None,
        }
    }
}

/// Downloads the APKs from the latest and any new releases of the configured repositories into
/// `repo_dir`. `temp_dir` must be on the same filesystem.
///
/// Release sources only push to the [`ReleaseQueue`], which ignores duplicates, so others can run
/// alongside the poller.
pub async fn monitor_releases(
    config: Config,
    repo_dir: &Path,
    temp_dir: &Path,
) -> eyre::Result<()> {
    if config.repos.is_empty() {
        info!("No GitHub repositories configured, release monitoring is disabled");
        return std::future::pending().await;
    }

    fs::create_dir_all(temp_dir)
        .wrap_err_with(|| format!("failed to create {}", temp_dir.display()))?;

    let client = GithubClient::new(config.token)?;
    let queue = ReleaseQueue::default();
    let downloader = Downloader::new(&client, &queue, repo_dir, temp_dir);
    let mut poller = Poller::new(&client, &queue, config.repos, config.poll_interval);

    tokio::join!(poller.run(), downloader.run());

    bail!("GitHub release monitor stopped unexpectedly")
}

fn deserialize_poll_interval<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Duration, D::Error> {
    let interval = Duration::from_secs(u64::deserialize(deserializer)?);
    if interval < MIN_POLL_INTERVAL {
        return Err(D::Error::custom(format!(
            "poll interval must be at least {} seconds",
            MIN_POLL_INTERVAL.as_secs()
        )));
    }
    Ok(interval)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config() {
        let config: Config = serde_saphyr::from_str(
            "repos: [a/one, b/two, A/One]\npoll_interval_secs: 120\ntoken: secret",
        )
        .unwrap();
        let repos: Vec<_> = config.repos.iter().map(|repo| repo.to_string()).collect();
        assert_eq!(repos, ["a/one", "b/two"]);
        assert_eq!(config.poll_interval, Duration::from_secs(120));
        assert_eq!(config.token.as_deref(), Some("secret"));

        let config: Config = serde_saphyr::from_str("repos: [a/one]").unwrap();
        assert_eq!(config.poll_interval, DEFAULT_POLL_INTERVAL);
        assert_eq!(config.token, None);
    }

    #[test]
    fn rejects_invalid_config() {
        for invalid in [
            "repos: [one]",
            "repos: [a/b/c]",
            "repos: [a/]",
            "repos: [a/..]",
            "repos: ['https://github.com/a/b']",
            "poll_interval_secs: 59",
            "poll_interval: 120",
        ] {
            assert!(
                serde_saphyr::from_str::<Config>(invalid).is_err(),
                "{invalid}"
            );
        }
    }
}
