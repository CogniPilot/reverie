//! Node transport for the native session manager projection.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::{
    history_index::{self, HistoryIndex, HistoryRefresh},
    unified,
};
use reverie_contracts::js_json::{Value, parse, stringify};

const JSON_DEPTH: usize = 128;

#[napi]
pub fn office_merge_unified_sessions(sources: String) -> napi::Result<String> {
    match parse(&sources, JSON_DEPTH) {
        Ok(Value::Object(sources)) => Ok(encode(&Value::Array(unified::merge(&sources)))),
        _ => Err(napi::Error::from_reason("Invalid unified session sources")),
    }
}

#[napi]
pub fn office_filter_unified_sessions(
    rows: String,
    query: Option<Utf16String>,
    offset: Option<f64>,
    limit: Option<f64>,
) -> napi::Result<String> {
    let rows = array(&rows)?;
    let query = query.as_ref().map(|text| &text[..]).unwrap_or_default();
    let page = unified::filter_and_paginate(rows, query, offset, limit);
    Ok(encode(&Value::Object(page)))
}

fn encode(value: &Value) -> String {
    let mut wire = String::new();
    stringify(value, &mut wire);
    wire
}

fn array(wire: &str) -> napi::Result<Vec<Value>> {
    match parse(wire, JSON_DEPTH) {
        Ok(Value::Array(rows)) => Ok(rows),
        _ => Err(napi::Error::from_reason("Invalid unified session rows")),
    }
}

#[napi]
pub fn office_project_history_index(
    rows: String,
    owners: String,
    live: String,
) -> napi::Result<String> {
    let items = history_index::project(&array(&rows)?, &array(&owners)?, &array(&live)?);
    Ok(encode(&Value::Array(items)))
}

#[napi]
pub struct OfficeHistoryRefresh(HistoryRefresh);

#[napi]
#[derive(Default)]
pub struct OfficeHistoryIndex(HistoryIndex);

#[napi]
impl OfficeHistoryIndex {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn replace(&mut self, rows: String, now: f64) -> napi::Result<()> {
        self.0.replace(array(&rows)?, now);
        Ok(())
    }

    #[napi]
    pub fn snapshot(&self) -> String {
        self.0.snapshot().to_owned()
    }

    #[napi]
    pub fn is_stale(&self, now: f64, ttl_ms: Option<f64>) -> bool {
        self.0.is_stale(now, ttl_ms)
    }

    #[napi]
    pub fn begin_refresh(&mut self, now: f64) -> Option<OfficeHistoryRefresh> {
        self.0.begin_refresh(now).map(OfficeHistoryRefresh)
    }

    #[napi]
    pub fn finish_refresh(&mut self, refresh: &OfficeHistoryRefresh) {
        self.0.finish_refresh(&refresh.0);
    }
}
