//! One cancellable discovery and liveness schedule per transcript watcher.
//! A callback can be queued on the console thread when the watcher stops.
use super::subagent_descriptions::{ParentDescriptions, ParentRead};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, MissedTickBehavior, interval_at},
};

mod directories;
pub use directories::Subscription;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Poll {
    Directories,
    Liveness,
}

impl Poll {
    fn period(self) -> Duration {
        match self {
            Self::Directories => Duration::from_secs(5),
            Self::Liveness => Duration::from_secs(10),
        }
    }
}

#[derive(Default)]
pub struct Monitor {
    active: Option<watch::Sender<()>>,
    directories: HashMap<PathBuf, directories::Active>,
    parents: ParentDescriptions,
}

pub struct Run {
    stopped: watch::Receiver<()>,
    directories: Weak<()>,
    liveness: Weak<()>,
}

pub struct Pass {
    stopped: watch::Receiver<()>,
    poll: Poll,
    _claim: Arc<()>,
}

impl Monitor {
    pub fn start(&mut self) -> Option<Run> {
        if self.running() {
            return None;
        }
        let (cancel, stopped) = watch::channel(());
        self.active = Some(cancel);
        Some(Run {
            stopped,
            directories: Weak::new(),
            liveness: Weak::new(),
        })
    }

    pub fn running(&self) -> bool {
        self.active.is_some()
    }

    pub fn parent_read(&mut self, path: PathBuf) -> Option<ParentRead> {
        self.running().then(|| self.parents.claim(path))
    }

    /// Only the initial directory list is subject to the four-hour history
    /// cutoff. A new notification is evidence of activity in its own right.
    pub fn admit_discovery(&self, initial: bool, modified: f64, now: f64) -> bool {
        const MAX_AGE_MS: f64 = 4.0 * 60.0 * 60.0 * 1000.0;
        self.running() && (!initial || now - modified <= MAX_AGE_MS)
    }

    pub fn owns(&self, pass: &Pass, poll: Poll) -> bool {
        pass.poll == poll
            && self
                .active
                .as_ref()
                .is_some_and(|source| pass.stopped.same_channel(&source.subscribe()))
    }

    pub fn stop(&mut self) {
        self.active = None;
        self.directories.clear();
        self.parents.clear();
    }
}

impl Run {
    /// Each kind may run once at a time. Closing a pass from a previous run
    /// cannot release a claim in a new run, even for the same directories.
    pub fn claim(&mut self, poll: Poll) -> Option<Pass> {
        let slot = match poll {
            Poll::Directories => &mut self.directories,
            Poll::Liveness => &mut self.liveness,
        };
        if self.stopped.has_changed().is_err() || slot.upgrade().is_some() {
            return None;
        }
        let claim = Arc::new(());
        *slot = Arc::downgrade(&claim);
        Some(Pass {
            stopped: self.stopped.clone(),
            poll,
            _claim: claim,
        })
    }

    /// The initial directory observation happens synchronously at startup.
    /// Skip missed intervals instead of adding work to a congested console.
    pub fn schedule<F: FnMut() -> bool + Send + 'static>(
        &self,
        poll: Poll,
        mut notify: F,
    ) -> impl Future<Output = ()> + Send + 'static + use<F> {
        let mut stopped = self.stopped.clone();
        let period = poll.period();
        let first = Instant::now() + period;
        async move {
            let mut ticks = interval_at(first, period);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = stopped.changed() => break,
                    _ = ticks.tick() => if !notify() { break; },
                }
            }
        }
    }
}

impl Pass {
    pub fn current(&self) -> bool {
        self.stopped.has_changed().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{sync::mpsc, time::advance};

    #[test]
    fn stop_revokes_queued_callbacks_and_does_not_serialize_restarts() {
        let mut monitor = Monitor::default();
        let mut old = monitor.start().unwrap();
        assert!(monitor.start().is_none());
        let census = old.claim(Poll::Liveness).unwrap();
        let directory = old.claim(Poll::Directories).unwrap();
        assert!(monitor.owns(&directory, Poll::Directories));
        assert!(!monitor.owns(&directory, Poll::Liveness));
        let mut other = Monitor::default();
        let _run = other.start().unwrap();
        assert!(!other.owns(&census, Poll::Liveness));
        assert!(old.claim(Poll::Liveness).is_none());
        assert!(old.claim(Poll::Directories).is_none());
        monitor.stop();
        let mut new = monitor.start().unwrap();
        let next = new.claim(Poll::Liveness).unwrap();
        assert!(!monitor.owns(&census, Poll::Liveness));
        assert!(!census.current() && !directory.current());
        drop(census);
        assert!(old.claim(Poll::Liveness).is_none());
        assert!(new.claim(Poll::Liveness).is_none());
        assert!(next.current());
        drop(next);
        assert!(new.claim(Poll::Liveness).is_some());
        drop(monitor);
        assert!(new.claim(Poll::Directories).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn each_clock_skips_missed_ticks_and_stops_with_the_owner() {
        for (poll, seconds) in [(Poll::Directories, 5), (Poll::Liveness, 10)] {
            let mut monitor = Monitor::default();
            let run = monitor.start().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let clock = tokio::spawn(run.schedule(poll, move || tx.send(()).is_ok()));
            tokio::task::yield_now().await;
            advance(Duration::from_secs(seconds - 1)).await;
            tokio::task::yield_now().await;
            assert!(rx.try_recv().is_err());
            advance(Duration::from_secs(1)).await;
            tokio::task::yield_now().await;
            assert_eq!(rx.try_recv(), Ok(()));
            advance(Duration::from_secs(60)).await;
            tokio::task::yield_now().await;
            assert_eq!(rx.try_recv(), Ok(()));
            assert!(rx.try_recv().is_err());
            monitor.stop();
            clock.await.unwrap();
            assert_eq!(rx.recv().await, None);
        }
    }
}
