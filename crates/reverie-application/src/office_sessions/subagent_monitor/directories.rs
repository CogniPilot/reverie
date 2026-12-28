//! A queued notification belongs to one live directory subscription, even
//! if the next scan has installed a replacement for exactly the same path.
use super::Monitor;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};
use tokio::task::JoinHandle;

pub(super) struct Active {
    identity: Arc<()>,
    task: JoinHandle<()>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub struct Subscription {
    path: PathBuf,
    identity: Weak<()>,
}

impl Subscription {
    pub fn current(&self) -> bool {
        self.identity.strong_count() > 0
    }
}

impl Monitor {
    pub fn watch_directory<E>(
        &mut self,
        path: PathBuf,
        open: impl FnOnce(&Path) -> Result<JoinHandle<()>, E>,
    ) -> Result<Option<Subscription>, E> {
        if !self.running() {
            return Ok(None);
        }
        if let Some(previous) = self.directories.get(&path) {
            if !previous.task.is_finished() {
                return Ok(None);
            }
            // A listener may have disappeared without acknowledging its last event.
            self.directories.remove(&path);
        }
        let task = open(&path)?;
        let identity = Arc::new(());
        let subscription = Subscription {
            path: path.clone(),
            identity: Arc::downgrade(&identity),
        };
        self.directories.insert(path, Active { identity, task });
        Ok(Some(subscription))
    }

    pub fn unwatch_directory(&mut self, subscription: &Subscription) {
        if self
            .directories
            .get(&subscription.path)
            .is_some_and(|active| {
                Weak::ptr_eq(&Arc::downgrade(&active.identity), &subscription.identity)
            })
        {
            self.directories.remove(&subscription.path);
        }
    }

    pub fn watched(&self) -> usize {
        self.directories.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::task::yield_now;

    fn subscribe(monitor: &mut Monitor) -> Option<Subscription> {
        monitor
            .watch_directory(PathBuf::from("project"), |_| {
                Ok::<_, ()>(tokio::spawn(std::future::pending()))
            })
            .unwrap()
    }

    #[tokio::test]
    async fn replacement_and_other_monitors_ignore_retired_callbacks() {
        let mut monitor = Monitor::default();
        let mut other = Monitor::default();
        assert!(subscribe(&mut monitor).is_none());
        let _run = monitor.start().unwrap();
        let _another = other.start().unwrap();
        let first = subscribe(&mut monitor).unwrap();
        let unrelated = subscribe(&mut other).unwrap();
        assert!(subscribe(&mut monitor).is_none());
        monitor.unwatch_directory(&unrelated);
        assert!(first.current());
        monitor.unwatch_directory(&first);
        assert!(!first.current());
        let replacement = subscribe(&mut monitor).unwrap();
        monitor.unwatch_directory(&first);
        assert!(replacement.current());
        assert_eq!(monitor.watched(), 1);
        monitor.stop();
        assert!(!replacement.current());
        assert!(unrelated.current());
        assert_eq!(monitor.watched(), 0);
        let _new = monitor.start().unwrap();
        let fresh = subscribe(&mut monitor).unwrap();
        monitor.unwatch_directory(&replacement);
        assert!(fresh.current());
        drop(monitor);
        assert!(!fresh.current());
    }

    #[tokio::test]
    async fn failed_open_and_terminated_listener_allow_a_new_scan() {
        let mut monitor = Monitor::default();
        let _run = monitor.start().unwrap();
        let failed = monitor.watch_directory("project".into(), |_| Err(()));
        assert!(failed.is_err());
        assert_eq!(monitor.watched(), 0);
        let terminated = monitor
            .watch_directory("project".into(), |_| Ok::<_, ()>(tokio::spawn(async {})))
            .unwrap()
            .unwrap();
        yield_now().await;
        let next = subscribe(&mut monitor).unwrap();
        assert!(!terminated.current());
        assert!(next.current());
    }
}
