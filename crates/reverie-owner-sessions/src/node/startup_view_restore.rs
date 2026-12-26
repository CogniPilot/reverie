//! Paired Office transport for one startup terminal restore.
use napi::{
    Result, Status,
    bindgen_prelude::{Env, Promise, PromiseRaw},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::office_sessions::viewer_restore::{RestoreStep, drive};
use tokio::sync::watch;

#[napi(string_enum = "kebab-case")]
pub enum OfficeStartupRestoreStep {
    Settled,
    Retry,
    Retired,
}

impl From<OfficeStartupRestoreStep> for RestoreStep {
    fn from(step: OfficeStartupRestoreStep) -> Self {
        match step {
            OfficeStartupRestoreStep::Settled => Self::Settled,
            OfficeStartupRestoreStep::Retry => Self::Retry,
            OfficeStartupRestoreStep::Retired => Self::Retired,
        }
    }
}

type RestoreAttempt =
    ThreadsafeFunction<u32, Promise<OfficeStartupRestoreStep>, u32, Status, false, true>;

#[derive(Default)]
enum Lifetime {
    #[default]
    Pending,
    Running(watch::Sender<()>),
    Closed,
}

#[napi]
#[derive(Default)]
pub struct OfficeStartupViewerRestore(Lifetime);

#[napi]
impl OfficeStartupViewerRestore {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn start<'env>(
        &mut self,
        env: &'env Env,
        attempt: RestoreAttempt,
    ) -> Result<Option<PromiseRaw<'env, ()>>> {
        if !matches!(self.0, Lifetime::Pending) {
            return Ok(None);
        }
        let (runtime, lifetime) = watch::channel(());
        let completion = env.spawn_future(async move {
            let attempt = &attempt;
            drive(lifetime, |delay_ms| async move {
                attempt
                    .call_async_catch(delay_ms)
                    .await?
                    .await
                    .map(Into::into)
            })
            .await
        })?;
        self.0 = Lifetime::Running(runtime);
        Ok(Some(completion))
    }

    #[napi]
    pub fn close(&mut self) {
        if let Lifetime::Running(runtime) = std::mem::replace(&mut self.0, Lifetime::Closed) {
            drop(runtime);
        }
    }
}
