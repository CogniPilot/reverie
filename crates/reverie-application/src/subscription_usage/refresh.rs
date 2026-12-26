use super::{Query, Reader, Reading, Selection, Unavailable};
use serde::Serialize;
use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    task::JoinSet,
    time::{Instant, timeout_at},
};

const PARALLEL_READS: usize = 3;
const REFRESH_BUDGET: Duration = Duration::from_secs(90);

#[derive(Default)]
pub struct Batch {
    completed: Vec<(usize, Arc<Reading>)>,
    failed: usize,
    timed_out: bool,
}

impl Batch {
    pub fn into_readings(self, count: usize) -> Vec<Option<Arc<Reading>>> {
        let mut readings = vec![None; count];
        for (index, reading) in self.completed {
            if let Some(slot) = readings.get_mut(index) {
                *slot = Some(reading);
            }
        }
        readings
    }

    pub fn view(&self) -> impl Serialize + '_ {
        BatchView {
            readings: self
                .completed
                .iter()
                .map(|(i, row)| (*i, row.as_ref()))
                .collect(),
            failed: self.failed,
            timed_out: self.timed_out,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchView<'a> {
    readings: Vec<(usize, &'a Reading)>,
    failed: usize,
    timed_out: bool,
}

impl Reader {
    pub async fn observed(&self, profiles: &[Selection], codex_binary: Option<PathBuf>) -> Batch {
        let reads = profiles
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, profile)| {
                let reader = self.clone();
                let query = Query {
                    profile,
                    codex_binary: codex_binary.clone(),
                    version: reader.version.clone(),
                };
                async move { (index, reader.cache.observed(query).await) }
            });
        refresh(reads, Duration::from_secs(2)).await
    }

    pub async fn refresh(&self, profiles: Vec<Selection>, codex_binary: Option<PathBuf>) -> Batch {
        let reads = profiles.into_iter().enumerate().map(|(index, profile)| {
            let reader = self.clone();
            let binary = codex_binary.clone();
            async move { (index, reader.read(profile, binary, false).await) }
        });
        refresh(reads, REFRESH_BUDGET).await
    }
}

async fn refresh<F>(mut reads: impl Iterator<Item = F>, budget: Duration) -> Batch
where
    F: Future<Output = (usize, Result<Arc<Reading>, Unavailable>)> + Send + 'static,
{
    let deadline = Instant::now() + budget;
    let mut active = JoinSet::new();
    for read in reads.by_ref().take(PARALLEL_READS) {
        active.spawn(read);
    }
    let mut batch = Batch::default();
    loop {
        match timeout_at(deadline, active.join_next()).await {
            Ok(Some(Ok((index, Ok(reading))))) => batch.completed.push((index, reading)),
            Ok(Some(_)) => batch.failed += 1,
            Ok(None) => break,
            Err(_) => {
                batch.timed_out = true;
                break;
            }
        }
        if let Some(read) = reads.next() {
            if Instant::now() >= deadline {
                batch.timed_out = true;
                break;
            }
            active.spawn(read);
        }
    }
    batch.completed.sort_by_key(|(index, _)| *index);
    batch
}

#[cfg(test)]
mod tests;
