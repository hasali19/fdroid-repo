use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use backon::{ExponentialBuilder, Retryable};
use eyre::{Context, ensure, eyre};
use reqwest::header::{
    ACCEPT, ETAG, HeaderMap, HeaderName, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED,
    RETRY_AFTER,
};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tracing::warn;

use super::feed;
use super::repo::RepoId;

const USER_AGENT: &str = "release-monitor/1.0";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const RETRY_MIN_DELAY: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 5000 });
const RETRY_MAX_DELAY: Duration = Duration::from_secs(60);
const MAX_RETRIES: usize = 4;
const DEFAULT_RATE_LIMIT_DELAY: Duration = Duration::from_secs(60);
const MAX_RATE_LIMIT_DELAY: Duration = Duration::from_secs(24 * 60 * 60);

pub struct GithubClient {
    http: Client,
    web_url: Url,
    api_url: Url,
    token: Option<String>,
}

impl GithubClient {
    pub fn new(token: Option<String>) -> eyre::Result<Self> {
        Self::with_urls("https://github.com", "https://api.github.com", token)
    }

    pub fn with_urls(web_url: &str, api_url: &str, token: Option<String>) -> eyre::Result<Self> {
        Ok(Self {
            http: Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT)
                .build()?,
            web_url: web_url.parse()?,
            api_url: api_url.parse()?,
            token,
        })
    }

    /// Fetches the releases feed, unless it's unchanged since `validators` were returned.
    pub async fn fetch_feed(
        &self,
        repo: &RepoId,
        validators: &Validators,
    ) -> eyre::Result<FeedResponse> {
        let url = build_url(&self.web_url, &[repo.owner(), repo.name(), "releases.atom"])?;
        with_retry(|| self.try_fetch_feed(&url, validators)).await
    }

    async fn try_fetch_feed(
        &self,
        url: &Url,
        validators: &Validators,
    ) -> eyre::Result<FeedResponse> {
        let mut request = self
            .http
            .get(url.clone())
            .header(ACCEPT, "application/atom+xml")
            .timeout(REQUEST_TIMEOUT);
        if let Some(etag) = &validators.etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        if let Some(last_modified) = &validators.last_modified {
            request = request.header(IF_MODIFIED_SINCE, last_modified);
        }

        let response = send(request).await?;
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(FeedResponse::NotModified);
        }

        let response = response.error_for_status()?;
        let validators = Validators::from_headers(response.headers());
        let tags = feed::parse_tags(&response.text().await?)?;
        Ok(FeedResponse::Modified { tags, validators })
    }

    /// Returns `None` if there's no published release for the tag.
    pub async fn fetch_release(&self, repo: &RepoId, tag: &str) -> eyre::Result<Option<Release>> {
        self.get_api(self.releases_url(repo, &["tags", tag])?).await
    }

    /// Prefers the release marked as latest, which is never a prerelease.
    pub async fn fetch_latest_tag(&self, repo: &RepoId) -> eyre::Result<Option<String>> {
        let latest: Option<ReleaseTag> =
            self.get_api(self.releases_url(repo, &["latest"])?).await?;
        if let Some(release) = latest {
            return Ok(Some(release.tag_name));
        }

        let mut url = self.releases_url(repo, &[])?;
        url.set_query(Some("per_page=1"));
        let releases: Option<Vec<ReleaseTag>> = self.get_api(url).await?;
        Ok(releases
            .and_then(|releases| releases.into_iter().next())
            .map(|release| release.tag_name))
    }

    pub async fn download_asset(&self, asset: &Asset, path: &Path) -> eyre::Result<()> {
        with_retry(|| self.try_download_asset(asset, path)).await
    }

    async fn try_download_asset(&self, asset: &Asset, path: &Path) -> eyre::Result<()> {
        let mut response = send(self.http.get(&asset.browser_download_url))
            .await?
            .error_for_status()?;

        let mut file = File::create(path)
            .await
            .wrap_err_with(|| format!("failed to create {}", path.display()))?;
        let mut size = 0;
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len() as u64;
            file.write_all(&chunk).await?;
        }
        file.sync_all().await?;

        ensure!(
            size == asset.size,
            "expected {} bytes but downloaded {size}",
            asset.size
        );
        Ok(())
    }

    fn releases_url(&self, repo: &RepoId, path: &[&str]) -> eyre::Result<Url> {
        let base = ["repos", repo.owner(), repo.name(), "releases"];
        build_url(&self.api_url, &[&base, path].concat())
    }

    /// Returns `None` if the resource doesn't exist.
    async fn get_api<T: DeserializeOwned>(&self, url: Url) -> eyre::Result<Option<T>> {
        with_retry(|| self.try_get_api(&url)).await
    }

    async fn try_get_api<T: DeserializeOwned>(&self, url: &Url) -> eyre::Result<Option<T>> {
        let mut request = self
            .http
            .get(url.clone())
            .header(ACCEPT, "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .timeout(REQUEST_TIMEOUT);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }

        let response = send(request).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }

        Ok(Some(response.error_for_status()?.json().await?))
    }
}

pub enum FeedResponse {
    NotModified,
    Modified {
        tags: Vec<String>,
        validators: Validators,
    },
}

#[derive(Debug, Default)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Validators {
    fn from_headers(headers: &HeaderMap) -> Self {
        let get = |name: HeaderName| Some(headers.get(name)?.to_str().ok()?.to_owned());
        Self {
            etag: get(ETAG),
            last_modified: get(LAST_MODIFIED),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Release {
    pub assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct ReleaseTag {
    tag_name: String,
}

#[derive(Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub state: String,
    pub size: u64,
    pub browser_download_url: String,
}

#[derive(Debug, Error)]
#[error("rate limited by GitHub for {}s", .retry_after.as_secs())]
struct RateLimited {
    retry_after: Duration,
}

async fn with_retry<T, F: Future<Output = eyre::Result<T>>>(
    operation: impl FnMut() -> F,
) -> eyre::Result<T> {
    let backoff = ExponentialBuilder::new()
        .with_min_delay(RETRY_MIN_DELAY)
        .with_max_delay(RETRY_MAX_DELAY)
        .with_max_times(MAX_RETRIES)
        .with_jitter();

    operation
        .retry(backoff)
        .when(is_transient)
        .adjust(|error, delay| {
            let delay = delay?;
            Some(match error.downcast_ref::<RateLimited>() {
                Some(limit) => delay.max(limit.retry_after),
                None => delay,
            })
        })
        .notify(|error, delay| {
            warn!(
                "GitHub request failed, retrying in {}s: {error:#}",
                delay.as_secs()
            );
        })
        .await
}

fn is_transient(error: &eyre::Report) -> bool {
    error.is::<RateLimited>()
        || error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| match error.status() {
                Some(status) => status.is_server_error(),
                None => !error.is_builder() && !error.is_redirect(),
            })
}

async fn send(request: RequestBuilder) -> eyre::Result<Response> {
    let response = request.send().await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    match rate_limit_delay(response.status(), response.headers(), now) {
        Some(retry_after) => Err(RateLimited { retry_after }.into()),
        None => Ok(response),
    }
}

fn rate_limit_delay(status: StatusCode, headers: &HeaderMap, now: u64) -> Option<Duration> {
    let get_header_u64 = |name: &str| headers.get(name)?.to_str().ok()?.parse::<u64>().ok();

    if !status.is_client_error() && !status.is_server_error() {
        return None;
    }

    // GitHub uses 403 for both permission errors and rate limits
    let is_exhausted = get_header_u64("x-ratelimit-remaining") == Some(0);
    let is_rate_limited = status == StatusCode::TOO_MANY_REQUESTS
        || headers.contains_key(RETRY_AFTER)
        || (status == StatusCode::FORBIDDEN && is_exhausted);
    if !is_rate_limited {
        return None;
    }

    let until_reset = || {
        let reset = get_header_u64("x-ratelimit-reset").filter(|_| is_exhausted)?;
        Some(reset.saturating_sub(now) + 1)
    };

    let delay = get_header_u64(RETRY_AFTER.as_str())
        .or_else(until_reset)
        .map_or(DEFAULT_RATE_LIMIT_DELAY, Duration::from_secs);

    Some(delay.min(MAX_RATE_LIMIT_DELAY))
}

fn build_url(base: &Url, segments: &[&str]) -> eyre::Result<Url> {
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|()| eyre!("invalid base url {base}"))?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::time::Instant;
    use wiremock::matchers::{any, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn fetch_with_responses(
        responses: Vec<ResponseTemplate>,
    ) -> (eyre::Result<FeedResponse>, usize) {
        let server = MockServer::start().await;
        for response in responses {
            Mock::given(any())
                .respond_with(response)
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        Mock::given(any())
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = GithubClient::with_urls(&server.uri(), &server.uri(), None).unwrap();
        let repo = "a/b".parse().unwrap();
        let result = client.fetch_feed(&repo, &Validators::default()).await;
        (result, server.received_requests().await.unwrap().len())
    }

    #[tokio::test]
    async fn retries_transient_errors() {
        let (result, requests) =
            fetch_with_responses(vec![ResponseTemplate::new(502), ResponseTemplate::new(304)])
                .await;
        assert!(result.is_ok());
        assert_eq!(requests, 2);

        let (result, requests) = fetch_with_responses(vec![]).await;
        assert!(result.is_err());
        assert_eq!(requests, MAX_RETRIES + 1);

        let (result, requests) = fetch_with_responses(vec![ResponseTemplate::new(404)]).await;
        assert!(result.is_err());
        assert_eq!(requests, 1);
    }

    #[tokio::test]
    async fn latest_tag_falls_back_to_prereleases() {
        let server = MockServer::start().await;
        Mock::given(path("/repos/a/b/releases"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!([{"tag_name": "v2-beta"}])),
            )
            .mount(&server)
            .await;

        let client = GithubClient::with_urls(&server.uri(), &server.uri(), None).unwrap();
        let fetch = async |repo: &str| {
            let repo = repo.parse().unwrap();
            client.fetch_latest_tag(&repo).await.unwrap()
        };
        assert_eq!(fetch("a/b").await.as_deref(), Some("v2-beta"));
        assert_eq!(fetch("c/d").await, None);
    }

    #[tokio::test]
    async fn waits_for_rate_limit_before_retrying() {
        let start = Instant::now();
        let (result, requests) = fetch_with_responses(vec![
            ResponseTemplate::new(429).insert_header("retry-after", "1"),
            ResponseTemplate::new(304),
        ])
        .await;
        assert!(result.is_ok());
        assert_eq!(requests, 2);
        assert!(start.elapsed() >= Duration::from_secs(1));
    }

    #[test]
    fn detects_rate_limits() {
        let delay = |status: u16, headers: &[(&'static str, &'static str)]| {
            let headers = headers
                .iter()
                .map(|(name, value)| (HeaderName::from_static(name), value.parse().unwrap()))
                .collect();
            rate_limit_delay(StatusCode::from_u16(status).unwrap(), &headers, 1000)
                .map(|delay| delay.as_secs())
        };

        let exhausted = [
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1100"),
        ];
        assert_eq!(delay(200, &exhausted), None);
        assert_eq!(delay(403, &exhausted), Some(101));
        assert_eq!(delay(403, &[("x-ratelimit-remaining", "5")]), None);
        assert_eq!(delay(403, &[("retry-after", "30")]), Some(30));
        assert_eq!(delay(503, &[("retry-after", "30")]), Some(30));
        assert_eq!(delay(429, &[]), Some(60));
        assert_eq!(delay(500, &[]), None);
    }

    #[test]
    fn encodes_tags_in_urls() {
        let base = "https://api.github.com".parse().unwrap();
        let url = build_url(&base, &["tags", "@a/b@1.0 #?"]).unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.github.com/tags/@a%2Fb@1.0%20%23%3F"
        );
    }
}
