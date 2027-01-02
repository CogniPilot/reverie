//! The live Office's run-summary registry. The console supplies session observations.
pub mod lane;
mod timeline;

use hashlink::LinkedHashMap;
use reverie_contracts::js_json::{self, Value};
use std::sync::{Arc, Mutex, MutexGuard};
type Result<T> = std::result::Result<T, String>;
use timeline::Timeline;

#[derive(Default)]
pub struct RunSummaries(LinkedHashMap<Vec<u16>, Arc<Mutex<Timeline>>>);

impl RunSummaries {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn size(&self) -> u32 {
        u32::try_from(self.0.len()).unwrap_or(u32::MAX)
    }

    pub fn open(&mut self, id: Vec<u16>, name: Vec<u16>, now: f64, replace: bool) -> RunSummary {
        if let Some(entry) = self.0.get_mut(&id) {
            if replace {
                *entry = Arc::new(Mutex::new(Timeline::new(id, name, now)));
            }
            return RunSummary(Arc::clone(entry));
        }
        let created = Arc::new(Mutex::new(Timeline::new(id.clone(), name, now)));
        self.0.insert(id, Arc::clone(&created));
        RunSummary(created)
    }

    pub fn get(&self, id: &[u16]) -> Option<RunSummary> {
        self.0.get::<[u16]>(id).cloned().map(RunSummary)
    }

    pub fn ids(&self) -> Vec<Vec<u16>> {
        self.0.keys().cloned().collect()
    }

    pub fn finish(&mut self, id: &[u16], now: f64) -> Result<()> {
        if let Some(summary) = self.0.remove::<[u16]>(id) {
            summary
                .lock()
                .map_err(|_| "Run-summary state unavailable".to_owned())?
                .stop(now)?;
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// A handle binds to one run. Replacing a registry entry never retargets a retained handle.
#[derive(Clone)]
pub struct RunSummary(Arc<Mutex<Timeline>>);

impl RunSummary {
    fn lock(&self) -> Result<MutexGuard<'_, Timeline>> {
        self.0
            .lock()
            .map_err(|_| "Run-summary state unavailable".to_owned())
    }

    pub fn summary_json(&self, now: f64) -> Result<String> {
        Ok(encode(self.lock()?.view(now)))
    }

    pub fn recent_json(&self, count: u32) -> Result<String> {
        Ok(encode(Value::Array(self.lock()?.recent(count as usize))))
    }

    pub fn set_name(&self, name: Vec<u16>) -> Result<()> {
        self.lock()?.rename(name);
        Ok(())
    }

    pub fn record_activity(&self, active: bool, now: f64) -> Result<()> {
        self.lock()?.activity(active, now)
    }

    pub fn record_tokens(&self, input: f64, output: f64, now: f64) -> Result<()> {
        self.lock()?.tokens(input, output, now)
    }

    pub fn record_maintenance(
        &self,
        compact: bool,
        tokens: f64,
        threshold: f64,
        now: f64,
    ) -> Result<()> {
        self.lock()?.maintenance(compact, tokens, threshold, now)
    }

    pub fn record_start(&self, mode: Vec<u16>, directory: Vec<u16>, now: f64) -> Result<()> {
        self.lock()?.start(mode, directory, now)
    }

    pub fn record_error(&self, title: Vec<u16>, details: Option<Vec<u16>>, now: f64) -> Result<()> {
        self.lock()?.error(title, details, now)
    }

    pub fn record_hook(
        &self,
        event: Vec<u16>,
        details: Option<Vec<u16>>,
        metadata_json: String,
        now: f64,
    ) -> Result<()> {
        let Ok(Value::Object(metadata)) = js_json::parse(&metadata_json, 128) else {
            return Err("Invalid run-summary hook metadata".into());
        };
        self.lock()?.hook(&event, details, metadata, now)
    }
}

fn encode(value: Value) -> String {
    let mut wire = String::new();
    js_json::stringify(&value, &mut wire);
    wire
}

#[cfg(test)]
mod tests;
