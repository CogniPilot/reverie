//! A burst of subagent discoveries shares one bounded read of its parent.
//! Readers can fill only their original slot. Dropping the watcher revokes
//! outstanding lookups, even when its replacement opens the same path.
use reverie_host::transcript_file::{ParentDescription, TranscriptFile};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{sync::OnceCell, time::Instant};

const LIFETIME: Duration = Duration::from_secs(5);

struct Snapshot {
    loaded: Instant,
    entries: Vec<ParentDescription>,
}

type Slot = OnceCell<Option<Snapshot>>;

#[derive(Default)]
pub struct ParentDescriptions {
    slots: HashMap<PathBuf, Arc<Slot>>,
    sweep: Option<Instant>,
    lifetime: Arc<()>,
}

pub struct ParentRead {
    path: PathBuf,
    slot: Arc<Slot>,
    lifetime: Weak<()>,
}

fn fresh(slot: &Slot, now: Instant) -> bool {
    match slot.get() {
        None => true, // The read is still in progress.
        Some(None) => false,
        Some(Some(result)) => now.duration_since(result.loaded) < LIFETIME,
    }
}

impl ParentDescriptions {
    pub fn claim(&mut self, path: PathBuf) -> ParentRead {
        let now = Instant::now();
        if self.sweep.is_none_or(|deadline| now >= deadline) {
            self.slots.retain(|_, slot| fresh(slot, now));
            self.sweep = Some(now + LIFETIME);
        }
        let slot = self.slots.entry(path.clone()).or_default();
        if !fresh(slot, now) {
            *slot = Arc::default();
        }
        ParentRead {
            path,
            slot: Arc::clone(slot),
            lifetime: Arc::downgrade(&self.lifetime),
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl ParentRead {
    pub async fn description(self, agent: &[u16]) -> Option<Vec<u16>> {
        self.lookup(agent, |path| async move {
            tokio::task::spawn_blocking(move || TranscriptFile::open(&path)?.parent_descriptions())
                .await
                .ok()?
                .ok()
        })
        .await
    }

    async fn lookup<F, Read>(self, agent: &[u16], read: F) -> Option<Vec<u16>>
    where
        F: FnOnce(PathBuf) -> Read,
        Read: Future<Output = Option<Vec<ParentDescription>>>,
    {
        self.lifetime.upgrade()?;
        let result = self
            .slot
            .get_or_init(|| async {
                let entries = read(self.path).await?;
                Some(Snapshot {
                    loaded: Instant::now(),
                    entries,
                })
            })
            .await
            .as_ref()?;
        self.lifetime.upgrade()?;
        let entry = result.entries.iter().find(|entry| entry.agent == agent)?;
        Some(entry.description.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{sync::oneshot, time::advance};

    fn parent() -> PathBuf {
        PathBuf::from("project/session.jsonl")
    }

    fn record(id: u16, value: u16) -> ParentDescription {
        ParentDescription {
            agent: vec![id],
            description: vec![value],
        }
    }

    async fn unexpected_read(path: PathBuf) -> Option<Vec<ParentDescription>> {
        panic!("cached parent was read again: {path:?}");
    }

    fn loaded(value: u16) -> impl Future<Output = Option<Vec<ParentDescription>>> {
        std::future::ready(Some(vec![record(1, value)]))
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_siblings_share_one_read_and_expire_from_completion() {
        let mut cache = ParentDescriptions::default();
        let (release, wait) = oneshot::channel();
        let first = cache.claim(parent());
        let second = cache.claim(parent());
        let first = first.lookup(&[1], |_| async {
            wait.await.unwrap();
            Some(vec![record(1, 11), record(2, 22)])
        });
        let second = async {
            advance(LIFETIME).await;
            release.send(()).unwrap();
            second.lookup(&[2], unexpected_read).await
        };
        assert_eq!(
            tokio::join!(biased; first, second),
            (Some(vec![11]), Some(vec![22]))
        );
        advance(LIFETIME - Duration::from_millis(1)).await;
        let hit = cache.claim(parent()).lookup(&[1], unexpected_read).await;
        assert_eq!(hit, Some(vec![11]));
        advance(Duration::from_millis(1)).await;
        let changed = cache.claim(parent()).lookup(&[1], |_| loaded(33)).await;
        assert_eq!(changed, Some(vec![33]));
    }

    #[tokio::test]
    async fn a_late_read_cannot_overwrite_a_restarted_watcher() {
        let mut cache = ParentDescriptions::default();
        let obsolete = cache.claim(parent());
        let value = obsolete
            .lookup(&[1], |_| async {
                cache.clear();
                let new = cache.claim(parent()).lookup(&[1], |_| loaded(2)).await;
                assert_eq!(new, Some(vec![2]));
                Some(vec![record(1, 1)])
            })
            .await;
        assert!(value.is_none());
        let current = cache.claim(parent()).lookup(&[1], unexpected_read).await;
        assert_eq!(current, Some(vec![2]));
    }

    #[tokio::test]
    async fn retry_failed_reads_and_keep_empty_snapshots_separate_by_path() {
        let mut cache = ParentDescriptions::default();
        assert_eq!(
            cache.claim(parent()).lookup(&[1], |_| async { None }).await,
            None
        );
        let retry = cache.claim(parent()).lookup(&[1], |_| loaded(3)).await;
        assert_eq!(retry, Some(vec![3]));
        let other = PathBuf::from("other/session.jsonl");
        assert_eq!(
            cache
                .claim(other.clone())
                .lookup(&[1], |_| async { Some(Vec::new()) })
                .await,
            None
        );
        let miss = cache.claim(other).lookup(&[1], unexpected_read).await;
        assert!(miss.is_none());
    }
}
