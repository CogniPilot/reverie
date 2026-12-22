use napi::{
    Env, Error, Result,
    bindgen_prelude::{PromiseRaw, within_runtime_if_available},
    tokio::task::spawn_blocking,
};
use napi_derive::napi;
use reverie_application::plan_history::{Input, Service};
use reverie_contracts::plan_usage_history_v1::MAX_FILE_BYTES;

#[napi]
pub struct OfficePlanHistory(Service);

#[napi]
pub async fn office_plan_terminal_report(wire: String) -> Result<String> {
    spawn_blocking(move || {
        let report = reverie_contracts::plan_report::render_wire(&wire).ok_or_else(unavailable)?;
        serde_json::to_string(&report).map_err(|_| unavailable())
    })
    .await
    .map_err(|_| unavailable())?
}

#[napi]
impl OfficePlanHistory {
    #[napi(constructor)]
    pub fn new(root: String, started_at: Option<f64>) -> Result<Self> {
        within_runtime_if_available(|| match started_at {
            Some(at) if at.is_finite() && at >= 0.0 => Service::start_at(root.into(), at as u64),
            Some(_) => None,
            None => Service::start(root.into()),
        })
        .map(Self)
        .ok_or_else(unavailable)
    }

    #[napi]
    pub fn refresh<'env>(&self, env: &'env Env, wire: String) -> Result<PromiseRaw<'env, String>> {
        let reply = self.0.submit(Input::Wire(wire)).ok_or_else(unavailable)?;
        env.spawn_future(async move {
            let snapshot = reply.await.map_err(|_| unavailable())?;
            let body = serde_json::to_string(&snapshot).map_err(|_| unavailable())?;
            if body.len() > 2 * MAX_FILE_BYTES + 1024 {
                return Err(unavailable());
            }
            Ok(body)
        })
    }

    #[napi]
    pub fn rows<'env>(&self, env: &'env Env, wire: String) -> Result<PromiseRaw<'env, String>> {
        let reply = self.0.rows(wire).ok_or_else(unavailable)?;
        env.spawn_future(async move {
            let view = reply
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?;
            let body = serde_json::to_string(&view).map_err(|_| unavailable())?;
            if body.len() > 2 * MAX_FILE_BYTES + 1024 {
                return Err(unavailable());
            }
            Ok(body)
        })
    }

    #[napi]
    pub fn settled<'env>(&self, env: &'env Env) -> Result<PromiseRaw<'env, ()>> {
        let reply = self.0.settled().ok_or_else(unavailable)?;
        env.spawn_future(async move { reply.await.map_err(|_| unavailable()) })
    }
}

fn unavailable() -> Error {
    Error::from_reason("Usage history service is unavailable")
}
