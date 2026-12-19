use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use tokio::time::{MissedTickBehavior, interval, sleep};
use tracing::{debug, info, warn};

use super::client::{FeedResponse, GithubClient, Validators};
use super::queue::ReleaseQueue;
use super::repo::RepoId;

const REQUEST_SPACING: Duration = Duration::from_secs(2);

/// Queues the latest release of each repo when first polled, then any new ones in its feed.
pub struct Poller<'a> {
    client: &'a GithubClient,
    queue: &'a ReleaseQueue,
    feeds: BTreeMap<RepoId, Option<FeedState>>,
    interval: Duration,
}

struct FeedState {
    validators: Validators,
    known_tags: BTreeSet<String>,
}

impl<'a> Poller<'a> {
    pub fn new(
        client: &'a GithubClient,
        queue: &'a ReleaseQueue,
        repos: BTreeSet<RepoId>,
        interval: Duration,
    ) -> Self {
        Self {
            client,
            queue,
            feeds: repos.into_iter().map(|repo| (repo, None)).collect(),
            interval,
        }
    }

    pub async fn run(&mut self) {
        info!(
            "Polling {} GitHub repositories for releases every {}s",
            self.feeds.len(),
            self.interval.as_secs()
        );

        let mut interval = interval(self.interval);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            interval.tick().await;
            for (repo, state) in &mut self.feeds {
                if let Err(e) = poll(self.client, self.queue, repo, state).await {
                    warn!("Failed to poll {repo} releases: {e:#}");
                }
                sleep(REQUEST_SPACING).await;
            }
        }
    }
}

async fn poll(
    client: &GithubClient,
    queue: &ReleaseQueue,
    repo: &RepoId,
    state: &mut Option<FeedState>,
) -> eyre::Result<()> {
    let default_validators = Validators::default();
    let validators = state
        .as_ref()
        .map_or(&default_validators, |state| &state.validators);

    let response = client.fetch_feed(repo, validators).await?;
    let FeedResponse::Modified { tags, validators } = response else {
        debug!("No changes to {repo} releases");
        return Ok(());
    };

    match state {
        Some(state) => {
            for tag in new_tags(&tags, &state.known_tags).iter().rev() {
                info!("Found new release {repo} {tag}");
                queue.push(repo, tag);
            }
            state.known_tags.extend(tags);
            state.validators = validators;
        }
        None => {
            // Fetched after the feed, so that a release published in between isn't missed
            match client.fetch_latest_tag(repo).await? {
                Some(tag) => {
                    info!("Monitoring {repo}, latest release is {tag}");
                    queue.push(repo, &tag);
                }
                None => info!("Monitoring {repo}, which has no releases yet"),
            }
            *state = Some(FeedState {
                validators,
                known_tags: tags.into_iter().collect(),
            });
        }
    }
    Ok(())
}

/// Returns the unknown tags listed before any known one. Deleting a release causes an older one
/// to appear at the end of the feed, which isn't new.
fn new_tags<'t>(tags: &'t [String], known: &BTreeSet<String>) -> Vec<&'t String> {
    let end = tags
        .iter()
        .rposition(|tag| known.contains(tag))
        .unwrap_or(tags.len());
    tags[..end]
        .iter()
        .filter(|tag| !known.contains(*tag))
        .collect()
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::*;
    use serde_json::json;

    #[test]
    fn finds_new_tags() {
        let find = |tags: &[&str], known: &[&str]| {
            let tags: Vec<_> = tags.iter().map(|tag| tag.to_string()).collect();
            let known = known.iter().map(|tag| tag.to_string()).collect();
            new_tags(&tags, &known)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        };

        assert_eq!(find(&["4", "3", "2"], &["2", "1"]), ["4", "3"]);
        assert_eq!(find(&["3", "2.1", "2"], &["3", "2"]), ["2.1"]);
        assert_eq!(find(&["3", "1", "0"], &["3", "2", "1"]), [""; 0]);
        assert_eq!(find(&["1"], &[]), ["1"]);
        assert_eq!(find(&[], &["1"]), [""; 0]);
    }

    #[tokio::test]
    async fn queues_latest_then_new_releases() {
        let server = MockServer::start().await;
        let repo: RepoId = "a/b".parse().unwrap();
        let client = GithubClient::with_urls(&server.uri(), &server.uri(), None).unwrap();
        let queue = ReleaseQueue::default();
        let mut state = None;

        let feed = |tags: &[&str], etag: &str| {
            let entries: String = tags
                .iter()
                .map(|tag| format!("<entry><id>x:Repository/1/{tag}</id></entry>"))
                .collect();
            ResponseTemplate::new(200)
                .insert_header("etag", etag)
                .insert_header("last-modified", "Sat, 19 Dec 2026 13:00:00 GMT")
                .set_body_string(format!("<feed>{entries}</feed>"))
        };

        Mock::given(path("/a/b/releases.atom"))
            .respond_with(feed(&["v1", "v0"], "\"1\""))
            .up_to_n_times(2)
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(path("/repos/a/b/releases/latest"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(5)
            .mount(&server)
            .await;
        assert!(poll(&client, &queue, &repo, &mut state).await.is_err());
        assert!(state.is_none());

        Mock::given(path("/repos/a/b/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"tag_name": "v1"})))
            .expect(1)
            .mount(&server)
            .await;
        poll(&client, &queue, &repo, &mut state).await.unwrap();
        assert_eq!(queue.tags(), ["v1"]);

        Mock::given(header("if-none-match", "\"1\""))
            .and(|request: &Request| {
                request.headers["if-modified-since"] == "Sat, 19 Dec 2026 13:00:00 GMT"
            })
            .respond_with(ResponseTemplate::new(304))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        poll(&client, &queue, &repo, &mut state).await.unwrap();
        assert_eq!(queue.tags(), ["v1"]);

        Mock::given(header("if-none-match", "\"1\""))
            .respond_with(feed(&["v3", "v2", "v1"], "\"2\""))
            .expect(1)
            .mount(&server)
            .await;
        poll(&client, &queue, &repo, &mut state).await.unwrap();
        assert_eq!(queue.tags(), ["v1", "v2", "v3"]);
    }
}
