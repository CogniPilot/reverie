//! Publish a bounded reminder on the Office thread. The timer never takes a
//! reference to thread-local session counters or the console's main store.
use super::{OfficeLiveSessions, OfficeUsageHistory};
use crate::node::session_usage::OfficeUsageUpdate;
use napi::{
    Error, Result, Status,
    bindgen_prelude::{ClassInstance, spawn},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use napi_derive::napi;
use std::{sync::Arc, time::Duration};
use tokio::{
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at},
};

const SAMPLE_PERIOD: Duration = Duration::from_secs(5 * 60);
type Listener = ThreadsafeFunction<OfficeUsageTick, (), OfficeUsageTick, Status, false, true, 1>;

#[napi]
pub struct OfficeUsageTick(Option<Arc<()>>);

#[napi]
pub struct OfficeUsageSubscription(Arc<()>);

impl OfficeUsageTick {
    fn take(&mut self, origin: &Arc<()>) -> bool {
        self.0
            .take()
            .is_some_and(|ticket| Arc::ptr_eq(&ticket, origin))
    }
}

pub(super) struct Sampler {
    origin: Arc<()>,
    task: JoinHandle<()>,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn sample(origin: Arc<()>, listener: Listener) {
    let mut interval = interval_at(Instant::now() + SAMPLE_PERIOD, SAMPLE_PERIOD);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let tick = OfficeUsageTick(Some(Arc::clone(&origin)));
        if listener.call(tick, ThreadsafeFunctionCallMode::NonBlocking) == Status::Closing {
            break;
        }
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn start_usage_sampling(&mut self, listener: Listener) -> Result<OfficeUsageSubscription> {
        if self.2.is_some() {
            return Err(Error::from_reason(
                "Session usage sampling is already active",
            ));
        }
        let origin = Arc::new(());
        self.2 = Some(Sampler {
            task: spawn(sample(Arc::clone(&origin), listener)),
            origin: Arc::clone(&origin),
        });
        Ok(OfficeUsageSubscription(origin))
    }

    #[napi]
    pub fn stop_usage_sampling(&mut self, subscription: &OfficeUsageSubscription) {
        if self
            .2
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(&active.origin, &subscription.0))
        {
            self.2 = None;
        }
    }

    /// An already queued notification may outlive the sampler that issued it.
    #[napi]
    pub fn record_usage_sample(
        &self,
        mut tick: ClassInstance<'_, OfficeUsageTick>,
        mut history: ClassInstance<'_, OfficeUsageHistory>,
        now: i64,
    ) -> Option<OfficeUsageUpdate> {
        let running = self.2.as_ref()?;
        tick.take(&running.origin)
            .then(|| history.record_live(&self.0, now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_belongs_to_one_clock_and_can_only_be_taken_once() {
        let clock = Arc::new(());
        let mut first = OfficeUsageTick(Some(Arc::clone(&clock)));
        let mut late = OfficeUsageTick(Some(Arc::clone(&clock)));
        assert!(first.take(&clock));
        assert!(!first.take(&clock));
        assert!(!late.take(&Arc::new(())));
        assert!(!late.take(&clock));
    }
}
