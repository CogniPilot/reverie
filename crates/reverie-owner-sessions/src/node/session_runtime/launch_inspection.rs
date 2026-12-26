//! Bounded argv observations of the original local provider launch.
use super::OfficeSessionRuntime;
use crate::node::deadline::Deadline;
use napi::{
    Result, Status,
    bindgen_prelude::{Env, Promise, PromiseRaw},
    threadsafe_function::ThreadsafeFunction,
    tokio::time::sleep,
};
use napi_derive::napi;
use reverie_core::session_terminal::runtime::RuntimeGeneration;
use std::{future::Future, time::Duration};
use tokio::sync::watch;

#[napi(string_enum = "kebab-case")]
pub enum OfficeLaunchInspectionReason {
    Ok,
    Flags,
    NoCli,
    Gone,
}

#[napi(object)]
pub struct OfficeLaunchObservation {
    pub missing: Vec<String>,
    pub reason: OfficeLaunchInspectionReason,
}

type ReadArgv =
    ThreadsafeFunction<u32, Promise<Option<OfficeLaunchObservation>>, u32, Status, false, true>;

struct InspectionSchedule {
    deadline: Deadline,
    interval: Duration,
    retries: u32,
}

#[napi]
pub struct OfficeLaunchInspection {
    pid: u32,
    generation: RuntimeGeneration,
    canceled: watch::Receiver<()>,
    schedule: Option<InspectionSchedule>,
}

#[napi]
impl OfficeLaunchInspection {
    #[napi]
    pub fn run<'env>(
        &mut self,
        env: &'env Env,
        read: ReadArgv,
    ) -> Result<PromiseRaw<'env, Option<OfficeLaunchObservation>>> {
        let schedule = self.schedule.take();
        let pid = self.pid;
        env.spawn_future(async move {
            let Some(schedule) = schedule else {
                return Ok(None);
            };
            schedule
                .observe(|| async { read.call_async_catch(pid).await?.await })
                .await
        })
    }
}

impl InspectionSchedule {
    async fn observe<F, Read>(self, read: Read) -> Result<Option<OfficeLaunchObservation>>
    where
        F: Future<Output = Result<Option<OfficeLaunchObservation>>>,
        Read: Fn() -> F,
    {
        if !self.deadline.wait().await {
            return Ok(None);
        }
        for _ in 0..self.retries {
            let observation = self.read(&read).await?;
            if !observation
                .as_ref()
                .is_some_and(|read| matches!(read.reason, OfficeLaunchInspectionReason::NoCli))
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

    async fn read<F>(&self, read: &impl Fn() -> F) -> Result<Option<OfficeLaunchObservation>>
    where
        F: Future<Output = Result<Option<OfficeLaunchObservation>>>,
    {
        self.deadline.while_live(read()).await.unwrap_or(Ok(None))
    }
}

#[napi]
impl OfficeSessionRuntime {
    #[napi]
    pub fn launch_inspection(
        &mut self,
        pid: u32,
        delay_ms: u32,
        retries: u32,
    ) -> OfficeLaunchInspection {
        let interval = Duration::from_millis(u64::from(delay_ms));
        let (timer, deadline) = Deadline::start(interval);
        let canceled = timer.subscribe();
        self.launch_inspection_timer = Some(timer);
        OfficeLaunchInspection {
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

    #[napi]
    pub fn launch_inspection_current(&self, inspection: &OfficeLaunchInspection) -> bool {
        inspection.canceled.has_changed().is_ok()
            && self
                .runtime
                .borrow()
                .generation_current(&inspection.generation)
    }

    #[napi]
    pub fn cancel_launch_inspection(&mut self) {
        self.launch_inspection_timer = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, future::pending, future::ready};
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
                        ready(Ok(Some(OfficeLaunchObservation {
                            missing: vec!["--example-flag".into()],
                            reason: OfficeLaunchInspectionReason::NoCli,
                        })))
                    })
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(reads.get(), 3);
                assert!(matches!(
                    observation.reason,
                    OfficeLaunchInspectionReason::NoCli
                ));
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
                        pending()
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
