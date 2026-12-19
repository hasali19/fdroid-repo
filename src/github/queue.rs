use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until};

use super::repo::RepoId;

/// Releases waiting to be downloaded.
#[derive(Default)]
pub struct ReleaseQueue {
    releases: Mutex<Vec<QueuedRelease>>,
    added: Notify,
}

#[derive(Clone, Debug)]
pub struct QueuedRelease {
    pub repo: RepoId,
    pub tag: String,
    pub queued_at: Instant,
    pub attempts: u32,
    next_attempt_at: Instant,
}

impl ReleaseQueue {
    /// Adds a release, unless it's already queued.
    pub fn push(&self, repo: &RepoId, tag: &str) {
        let mut releases = self.releases.lock().unwrap();
        if releases.iter().any(|r| r.repo == *repo && r.tag == tag) {
            return;
        }

        let now = Instant::now();
        releases.push(QueuedRelease {
            repo: repo.clone(),
            tag: tag.to_owned(),
            queued_at: now,
            attempts: 0,
            next_attempt_at: now,
        });
        self.added.notify_one();
    }

    /// Waits for a release to be due. It stays queued until it's passed to [`Self::remove`].
    pub async fn next(&self) -> QueuedRelease {
        loop {
            let Some(release) = self.peek() else {
                self.added.notified().await;
                continue;
            };

            if release.next_attempt_at <= Instant::now() {
                return release;
            }

            tokio::select! {
                _ = sleep_until(release.next_attempt_at) => {}
                _ = self.added.notified() => {}
            }
        }
    }

    pub fn reschedule(&self, release: &QueuedRelease, attempts: u32, delay: Duration) {
        let mut releases = self.releases.lock().unwrap();
        if let Some(queued) = releases.iter_mut().find(|r| r.is_same(release)) {
            queued.attempts = attempts;
            queued.next_attempt_at = Instant::now() + delay;
        }
    }

    pub fn remove(&self, release: &QueuedRelease) {
        self.releases
            .lock()
            .unwrap()
            .retain(|r| !r.is_same(release));
    }

    fn peek(&self) -> Option<QueuedRelease> {
        let releases = self.releases.lock().unwrap();
        releases.iter().min_by_key(|r| r.next_attempt_at).cloned()
    }

    #[cfg(test)]
    pub fn tags(&self) -> Vec<String> {
        let releases = self.releases.lock().unwrap();
        releases.iter().map(|r| r.tag.clone()).collect()
    }
}

impl QueuedRelease {
    fn is_same(&self, other: &Self) -> bool {
        self.repo == other.repo && self.tag == other.tag
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn deduplicates_and_orders_releases() {
        let repo: RepoId = "a/b".parse().unwrap();
        let queue = ReleaseQueue::default();
        queue.push(&repo, "v1");
        queue.push(&repo, "v1");
        queue.push(&repo, "v2");
        assert_eq!(queue.tags(), ["v1", "v2"]);

        let delay = Duration::from_secs(60);
        let start = Instant::now();
        let first = queue.next().await;
        assert_eq!(first.tag, "v1");
        queue.reschedule(&first, 1, delay);

        let second = queue.next().await;
        assert_eq!(second.tag, "v2");
        assert_eq!(start.elapsed(), Duration::ZERO);
        queue.remove(&second);

        let first = queue.next().await;
        assert_eq!((first.tag.as_str(), first.attempts), ("v1", 1));
        assert!(start.elapsed() >= delay);
    }
}
