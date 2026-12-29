//! Backup data cannot authorize a second delivery. Keep current job and run
//! evidence while invalidating every execution generation before publication.
use super::{Object, Result, Value, invalid, take_table};
use std::collections::HashSet;

fn row_id(row: &Object, field: &str) -> Result<Vec<u16>> {
    match row.get(field) {
        Some(Value::String(id)) => Ok(id.clone()),
        _ => Err(invalid()),
    }
}

pub(super) fn fence(state: &mut Object, retained: Option<Object>) -> Result<()> {
    let mut retained = retained.unwrap_or_default();
    let mut current = HashSet::new();
    let mut jobs = take_table(state, "cronJobs")?;
    for (_, row) in take_table(&mut retained, "cronJobs")?
        .unwrap_or_default()
        .into_entries()
    {
        let Value::Object(job) = row else {
            return Err(invalid());
        };
        let id = row_id(&job, "id")?;
        current.insert(id.clone());
        jobs.get_or_insert_default().insert(id, Value::Object(job));
    }
    if let Some(jobs) = jobs {
        state.set("cronJobs", Value::Object(disable(jobs)?));
    }
    let mut runs = take_table(state, "cronJobRuns")?;
    for (_, row) in take_table(&mut retained, "cronJobRuns")?
        .unwrap_or_default()
        .into_entries()
    {
        let Value::Object(run) = row else {
            return Err(invalid());
        };
        if current.contains(&row_id(&run, "cronJobId")?) {
            runs.get_or_insert_default()
                .insert(row_id(&run, "id")?, Value::Object(run));
        }
    }
    if let Some(runs) = runs {
        state.set("cronJobRuns", Value::Object(runs));
    }
    Ok(())
}

fn disable(jobs: Object) -> Result<Object> {
    let mut fenced = Object::default();
    for (key, row) in jobs.into_entries() {
        let Value::Object(mut job) = row else {
            return Err(invalid());
        };
        job.set("enabled", Value::Bool(false));
        job.set("nextRunAt", Value::Null);
        job.set("recoveryUncertain", Value::Bool(true));
        job.remove_named("watchGeneration");
        fenced.insert(key, Value::Object(job));
    }
    Ok(fenced)
}
