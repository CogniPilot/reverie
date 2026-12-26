//! The live Office's run-summary registry. The console supplies session observations.
mod timeline;

use indexmap::IndexMap;
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::js_json::{self, Value};
use std::{cell::RefCell, rc::Rc};
use timeline::{Timeline, utf16};

#[napi]
#[derive(Default)]
pub struct OfficeRunSummaries(IndexMap<Vec<u16>, Rc<RefCell<Timeline>>>);

#[napi]
impl OfficeRunSummaries {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn size(&self) -> u32 {
        u32::try_from(self.0.len()).unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn open(
        &mut self,
        id: Utf16String,
        name: Utf16String,
        now: f64,
        replace: bool,
    ) -> OfficeRunSummary {
        let id = id.to_vec();
        let create = || Rc::new(RefCell::new(Timeline::new(id.clone(), name.to_vec(), now)));
        if replace {
            let created = create();
            self.0.insert(id, Rc::clone(&created));
            return OfficeRunSummary(created);
        }
        let entry = self.0.entry(id.clone()).or_insert_with(create);
        OfficeRunSummary(Rc::clone(entry))
    }

    #[napi]
    pub fn get(&self, id: Utf16String) -> Option<OfficeRunSummary> {
        self.0.get::<[u16]>(&id).cloned().map(OfficeRunSummary)
    }

    #[napi]
    pub fn ids(&self) -> Vec<Utf16String> {
        self.0.keys().map(|id| id.clone().into()).collect()
    }

    #[napi]
    pub fn finish(&mut self, id: Utf16String, now: f64) -> Result<()> {
        if let Some(summary) = self.0.shift_remove::<[u16]>(&id) {
            summary.borrow_mut().stop(now).map_err(Error::from_reason)?;
        }
        Ok(())
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// A handle binds to one run. Replacing a registry entry never retargets a retained handle.
#[napi]
pub struct OfficeRunSummary(Rc<RefCell<Timeline>>);

#[napi]
impl OfficeRunSummary {
    #[napi]
    pub fn summary_json(&self, now: f64) -> String {
        encode(self.0.borrow().view(now))
    }

    #[napi]
    pub fn recent_json(&self, count: u32) -> String {
        encode(Value::Array(self.0.borrow().recent(count as usize)))
    }

    #[napi]
    pub fn set_name(&self, name: Utf16String) {
        self.0.borrow_mut().rename(name.to_vec());
    }

    #[napi]
    pub fn record_activity(&self, active: bool, now: f64) -> Result<()> {
        self.0
            .borrow_mut()
            .activity(active, now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_tokens(&self, input: f64, output: f64, now: f64) -> Result<()> {
        self.0
            .borrow_mut()
            .tokens(input, output, now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_maintenance(
        &self,
        compact: bool,
        tokens: f64,
        threshold: f64,
        now: f64,
    ) -> Result<()> {
        self.0
            .borrow_mut()
            .maintenance(compact, tokens, threshold, now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_start(&self, mode: Utf16String, directory: Utf16String, now: f64) -> Result<()> {
        self.0
            .borrow_mut()
            .start(mode.to_vec(), directory.to_vec(), now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_error(
        &self,
        title: Utf16String,
        details: Option<Utf16String>,
        now: f64,
    ) -> Result<()> {
        self.0
            .borrow_mut()
            .error(title.to_vec(), utf16(details), now)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn record_hook(
        &self,
        event: Utf16String,
        details: Option<Utf16String>,
        metadata_json: String,
        now: f64,
    ) -> Result<()> {
        let Ok(Value::Object(metadata)) = js_json::parse(&metadata_json, 128) else {
            return Err(Error::from_reason("Invalid run-summary hook metadata"));
        };
        self.0
            .borrow_mut()
            .hook(&event, utf16(details), metadata, now)
            .map_err(Error::from_reason)
    }
}

fn encode(value: Value) -> String {
    let mut wire = String::new();
    js_json::stringify(&value, &mut wire);
    wire
}

#[cfg(test)]
mod tests;
