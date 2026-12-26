use napi::{
    Env, Error, Result,
    bindgen_prelude::{PromiseRaw, within_runtime_if_available},
};
use napi_derive::napi;
use reverie_application::plan_cost::Service;
use reverie_store::plan_cost::MAX_BYTES;

#[napi]
pub struct OfficePlanCost(Service);

#[napi]
impl OfficePlanCost {
    #[napi(constructor)]
    pub fn new(root: String) -> Result<Self> {
        within_runtime_if_available(|| Service::start(root.into()))
            .map(Self)
            .ok_or_else(unavailable)
    }

    #[napi]
    pub fn record<'env>(
        &self,
        env: &'env Env,
        session: String,
        cost: f64,
        at: Option<f64>,
    ) -> Result<PromiseRaw<'env, ()>> {
        let reply = self.0.record(session, cost, at).ok_or_else(unavailable)?;
        env.spawn_future(async move {
            reply
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())
        })
    }

    #[napi]
    pub fn snapshot<'env>(&self, env: &'env Env) -> Result<PromiseRaw<'env, String>> {
        let reply = self.0.snapshot().ok_or_else(unavailable)?;
        env.spawn_future(async move {
            let history = reply
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;
            let wire = serde_json::to_string(&history).map_err(|_| unavailable())?;
            if wire.len() > MAX_BYTES {
                return Err(unavailable());
            }
            Ok(wire)
        })
    }

    #[napi]
    pub fn flush<'env>(&self, env: &'env Env) -> Result<PromiseRaw<'env, ()>> {
        let reply = self.0.flush().ok_or_else(unavailable)?;
        env.spawn_future(async move {
            reply
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())
        })
    }
}

fn unavailable() -> Error {
    Error::from_reason("Plan cost telemetry is unavailable")
}
