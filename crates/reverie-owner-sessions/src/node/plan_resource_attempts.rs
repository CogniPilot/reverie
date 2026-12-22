use napi::{Error, Result, tokio::task::spawn_blocking};
use napi_derive::napi;
use reverie_store::{
    StoreError,
    plan_resource_attempts::{Ledger, Phase},
};
use std::path::Path;

#[napi]
pub async fn office_read_plan_resource_attempts(
    file: String,
    owner: Option<String>,
    id: Option<String>,
) -> Result<String> {
    with_ledger(file, move |ledger| {
        let rows = match id {
            Some(id) => ledger
                .settled(&id, owner.as_deref())
                .map(|row| row.into_iter().collect()),
            None => ledger.active(owner.as_deref()),
        }
        .map_err(attempt_error)?;
        serde_json::to_string(&rows)
            .map_err(|_| Error::from_reason("Resource attempts are unavailable"))
    })
    .await
}

#[napi]
pub async fn office_start_plan_resource_attempt(
    file: String,
    id: String,
    employee: String,
    owner: Option<String>,
    completed: Vec<String>,
) -> Result<()> {
    with_ledger(file, move |ledger| {
        ledger
            .start(id, employee, owner, &completed)
            .map_err(attempt_error)
    })
    .await
}

#[napi]
pub async fn office_set_plan_resource_attempt_phase(
    file: String,
    id: String,
    owner: Option<String>,
    phase: String,
) -> Result<()> {
    let phase = match phase.as_str() {
        "dispatching" => Phase::Dispatching,
        "not-started" => Phase::NotStarted,
        _ => return Err(Error::from_reason("Invalid resource attempt phase")),
    };
    with_ledger(file, move |ledger| {
        ledger
            .dispatch(&id, owner.as_deref(), phase)
            .map_err(|error| {
                Error::from_reason(format!("Resource dispatch boundary changed ({error})"))
            })
    })
    .await
}

async fn with_ledger<T: Send + 'static>(
    file: String,
    task: impl FnOnce(Ledger) -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(move || task(Ledger::new(Path::new(&file)).map_err(attempt_error)?))
        .await
        .map_err(|_| Error::from_reason("Resource attempt did not settle"))?
}

fn attempt_error(error: StoreError) -> Error {
    Error::from_reason(format!(
        "Resource attempt history requires inspection ({error})"
    ))
}
