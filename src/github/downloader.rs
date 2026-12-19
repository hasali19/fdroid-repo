use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use backon::{BackoffBuilder, ExponentialBuilder};
use eyre::Context;
use tracing::{info, warn};

use super::client::{Asset, GithubClient};
use super::queue::{QueuedRelease, ReleaseQueue};

const RETRY_DELAY: Duration = Duration::from_secs(5 * 60);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60 * 60);
const RECHECK_DELAY: Duration = Duration::from_secs(15 * 60);
const APK_WAIT_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

/// Downloads the APKs attached to queued releases.
///
/// APKs are often uploaded some time after the release or its tag appears. Releases without any
/// are retried for a while, and those with some are checked until there's nothing new. APKs already
/// in `repo_dir` are skipped, so there's no need to keep track of previous downloads.
pub struct Downloader<'a> {
    client: &'a GithubClient,
    queue: &'a ReleaseQueue,
    repo_dir: &'a Path,
    temp_dir: &'a Path,
}

#[derive(Debug, PartialEq)]
enum DownloadResult {
    NoApks,
    Downloaded,
    UpToDate,
}

impl<'a> Downloader<'a> {
    /// `temp_dir` must be on the same filesystem as `repo_dir`.
    pub fn new(
        client: &'a GithubClient,
        queue: &'a ReleaseQueue,
        repo_dir: &'a Path,
        temp_dir: &'a Path,
    ) -> Self {
        Self {
            client,
            queue,
            repo_dir,
            temp_dir,
        }
    }

    pub async fn run(&self) {
        loop {
            let release = self.queue.next().await;
            let result = self.download_apks(&release).await;
            self.update_queue(&release, result);
        }
    }

    async fn download_apks(&self, release: &QueuedRelease) -> eyre::Result<DownloadResult> {
        let QueuedRelease { repo, tag, .. } = release;

        let assets = self
            .client
            .fetch_release(repo, tag)
            .await?
            .map_or_else(Vec::new, |release| release.assets);

        let mut outcome = DownloadResult::NoApks;
        for asset in assets.iter().filter(|asset| is_uploaded_apk(asset)) {
            let file_name = apk_file_name(release, &asset.name);
            let path = self.repo_dir.join(&file_name);

            if file_size(&path)? == Some(asset.size) {
                if outcome == DownloadResult::NoApks {
                    outcome = DownloadResult::UpToDate;
                }
                continue;
            }

            info!("Downloading {} from {repo} {tag}", asset.name);
            let temp_path = self.temp_dir.join(&file_name);
            let result = self.client.download_asset(asset, &temp_path).await;
            if result.is_err() {
                let _ = fs::remove_file(&temp_path);
            }
            result.wrap_err_with(|| format!("failed to download {}", asset.name))?;

            fs::rename(&temp_path, &path)
                .wrap_err_with(|| format!("failed to move APK to {}", path.display()))?;
            info!("Added {file_name}");
            outcome = DownloadResult::Downloaded;
        }

        Ok(outcome)
    }

    fn update_queue(&self, release: &QueuedRelease, result: eyre::Result<DownloadResult>) {
        let QueuedRelease { repo, tag, .. } = release;
        let backoff = retry_delay(release.attempts);
        let attempts = release.attempts.saturating_add(1);

        match result {
            Ok(DownloadResult::UpToDate) => {
                info!("Finished downloading {repo} {tag}");
                self.queue.remove(release)
            }
            Ok(DownloadResult::Downloaded) => self.queue.reschedule(release, 0, RECHECK_DELAY),
            Ok(DownloadResult::NoApks) => {
                if release.queued_at.elapsed() >= APK_WAIT_LIMIT {
                    info!("Giving up on {repo} {tag} as it has no APKs");
                    return self.queue.remove(release);
                }
                info!(
                    "No APKs in {repo} {tag} yet, checking again in {}s",
                    backoff.as_secs()
                );
                self.queue.reschedule(release, attempts, backoff)
            }
            Err(e) => {
                warn!(
                    "Failed to download {repo} {tag}, retrying in {}s: {e:#}",
                    backoff.as_secs()
                );
                self.queue.reschedule(release, attempts, backoff)
            }
        }
    }
}

fn retry_delay(attempts: u32) -> Duration {
    ExponentialBuilder::new()
        .with_min_delay(RETRY_DELAY)
        .with_max_delay(MAX_RETRY_DELAY)
        .without_max_times()
        .build()
        .nth(attempts as usize)
        .unwrap_or(MAX_RETRY_DELAY)
}

fn is_uploaded_apk(asset: &Asset) -> bool {
    asset.state == "uploaded"
        && Path::new(&asset.name)
            .extension()
            .is_some_and(|ext| ext == "apk")
}

/// Includes the repo and tag, as asset names are often the same across releases.
fn apk_file_name(release: &QueuedRelease, asset_name: &str) -> String {
    format!(
        "{}_{}_{}_{asset_name}",
        release.repo.owner(),
        release.repo.name(),
        release.tag
    )
    .replace(
        |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-' | '_' | '+'),
        "_",
    )
}

fn file_size(path: &Path) -> eyre::Result<Option<u64>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata.len())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).wrap_err_with(|| format!("failed to read {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::github::repo::RepoId;

    #[test]
    fn retry_delay_is_capped() {
        assert_eq!(retry_delay(0), RETRY_DELAY);
        assert_eq!(retry_delay(2), RETRY_DELAY * 4);
        assert_eq!(retry_delay(100), MAX_RETRY_DELAY);
    }

    #[tokio::test]
    async fn downloads_apks_until_up_to_date() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let repo_dir = dir.path().join("repo");
        fs::create_dir(&repo_dir).unwrap();

        let repo: RepoId = "a/b".parse().unwrap();
        let client =
            GithubClient::with_urls(&server.uri(), &server.uri(), Some("secret".into())).unwrap();
        let queue = ReleaseQueue::default();
        let temp_dir = dir.path().join("downloads");
        fs::create_dir(&temp_dir).unwrap();
        let downloader = Downloader::new(&client, &queue, &repo_dir, &temp_dir);

        queue.push(&repo, "rel/1");
        let release = queue.next().await;
        assert_eq!(
            downloader.download_apks(&release).await.unwrap(),
            DownloadResult::NoApks
        );

        let asset = |name: &str, state: &str, size: u64| {
            json!({
                "name": name,
                "state": state,
                "size": size,
                "browser_download_url": format!("{}/download/{name}", server.uri()),
            })
        };
        Mock::given(path("/repos/a/b/releases/tags/rel%2F1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "assets": [
                    asset("app.apk", "uploaded", 3),
                    asset("pending.apk", "starter", 3),
                    asset("source.zip", "uploaded", 3),
                ],
            })))
            .mount(&server)
            .await;

        Mock::given(path("/download/app.apk"))
            .respond_with(ResponseTemplate::new(200).set_body_string("no"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        assert!(downloader.download_apks(&release).await.is_err());
        assert_eq!(fs::read_dir(&repo_dir).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&temp_dir).unwrap().count(), 0);

        Mock::given(path("/download/app.apk"))
            .respond_with(ResponseTemplate::new(200).set_body_string("apk"))
            .expect(1)
            .mount(&server)
            .await;
        let outcome = downloader.download_apks(&release).await.unwrap();
        assert_eq!(outcome, DownloadResult::Downloaded);
        assert_eq!(
            fs::read_to_string(repo_dir.join("a_b_rel_1_app.apk")).unwrap(),
            "apk"
        );
        assert_eq!(fs::read_dir(&repo_dir).unwrap().count(), 1);
        downloader.update_queue(&release, Ok(outcome));
        assert_eq!(queue.tags(), ["rel/1"]);

        let outcome = downloader.download_apks(&release).await.unwrap();
        assert_eq!(outcome, DownloadResult::UpToDate);
        downloader.update_queue(&release, Ok(outcome));
        assert!(queue.tags().is_empty());

        for request in server.received_requests().await.unwrap() {
            let is_api = request.url.path().starts_with("/repos/");
            assert_eq!(request.headers.contains_key("authorization"), is_api);
        }
    }
}
