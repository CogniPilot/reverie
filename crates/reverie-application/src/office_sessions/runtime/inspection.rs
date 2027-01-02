//! Bounded argv observations keep their original runtime and cancellation.
use super::RuntimeOwner;
use crate::deadline::Deadline;
use reverie_core::session_terminal::runtime::RuntimeGeneration;
use std::{future::Future, time::Duration};
use tokio::{sync::watch, time::sleep};

pub enum InspectionReason {
    Ok,
    Flags,
    NoCli,
    Gone,
}

pub struct LaunchObservation {
    pub missing: Vec<String>,
    pub reason: InspectionReason,
}

pub struct InspectionSchedule {
    deadline: Deadline,
    interval: Duration,
    retries: u32,
}

pub struct LaunchInspection {
    pid: u32,
    generation: RuntimeGeneration,
    canceled: watch::Receiver<()>,
    schedule: Option<InspectionSchedule>,
}

impl LaunchInspection {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn take_schedule(&mut self) -> Option<InspectionSchedule> {
        self.schedule.take()
    }
}

impl InspectionSchedule {
    pub async fn observe<F, Read, E>(self, read: Read) -> Result<Option<LaunchObservation>, E>
    where
        F: Future<Output = Result<Option<LaunchObservation>, E>>,
        Read: Fn() -> F,
    {
        if !self.deadline.wait().await {
            return Ok(None);
        }
        for _ in 0..self.retries {
            let observation = self.read(&read).await?;
            if !observation
                .as_ref()
                .is_some_and(|read| matches!(read.reason, InspectionReason::NoCli))
            {
                return Ok(observation);
            }
            if self
                .deadline
                .while_live(sleep(self.interval))
                .await
                .is_none()
            {
                return Ok(None);
            }
        }
        self.read(&read).await
    }

    async fn read<F, E>(&self, read: &impl Fn() -> F) -> Result<Option<LaunchObservation>, E>
    where
        F: Future<Output = Result<Option<LaunchObservation>, E>>,
    {
        self.deadline.while_live(read()).await.unwrap_or(Ok(None))
    }
}

impl RuntimeOwner {
    pub fn launch_inspection(&mut self, pid: u32, delay_ms: u32, retries: u32) -> LaunchInspection {
        let interval = Duration::from_millis(u64::from(delay_ms));
        let (timer, deadline) = Deadline::start(interval);
        let canceled = timer.subscribe();
        self.launch_inspection_timer = Some(timer);
        LaunchInspection {
            pid,
            generation: self.runtime.borrow().generation(),
            canceled,
            schedule: Some(InspectionSchedule {
                deadline,
                interval,
                retries,
            }),
        }
    }

    pub fn launch_inspection_current(&self, inspection: &LaunchInspection) -> bool {
        inspection.canceled.has_changed().is_ok()
            && self
                .runtime
                .borrow()
                .generation_current(&inspection.generation)
    }

    pub fn cancel_launch_inspection(&mut self) {
        self.launch_inspection_timer = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        future::{pending, ready},
    };
    use tokio::{runtime::Builder, sync::Notify};

    fn schedule(retries: u32) -> (watch::Sender<()>, InspectionSchedule) {
        let interval = Duration::ZERO;
        let (cancel, deadline) = Deadline::start(interval);
        (
            cancel,
            InspectionSchedule {
                deadline,
                interval,
                retries,
            },
        )
    }

    #[test]
    fn reports_no_cli_after_one_initial_read_and_the_configured_retries() {
        Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (_cancel, schedule) = schedule(2);
                let reads = Cell::new(0);
                let observation = schedule
                    .observe(|| {
                        reads.set(reads.get() + 1);
                        ready(Ok::<_, ()>(Some(LaunchObservation {
                            missing: vec!["--example-flag".into()],
                            reason: InspectionReason::NoCli,
                        })))
                    })
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(reads.get(), 3);
                assert!(matches!(observation.reason, InspectionReason::NoCli));
            });
    }

    #[test]
    fn cancels_a_pending_read_when_the_launch_is_retired() {
        Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (cancel, schedule) = schedule(2);
                let read_started = Notify::new();
                let (result, ()) = tokio::join!(
                    schedule.observe(|| {
                        read_started.notify_one();
                        pending::<Result<Option<LaunchObservation>, ()>>()
                    }),
                    async {
                        read_started.notified().await;
                        drop(cancel);
                    },
                );
                assert!(result.unwrap().is_none());
            });
    }
}
