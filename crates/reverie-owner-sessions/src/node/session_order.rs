//! Node transport for Rust's session order and owner projections.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_order::{self, Id, Projection};

fn ids(values: Vec<Utf16String>) -> Vec<Id> {
    values.into_iter().map(|value| value.to_vec()).collect()
}

fn wire(values: Vec<Id>) -> Vec<Utf16String> {
    values.into_iter().map(Into::into).collect()
}

#[napi]
pub fn office_normalize_session_order(order: Vec<Utf16String>) -> Vec<Utf16String> {
    wire(session_order::normalize(ids(order)))
}

#[napi]
pub fn office_merge_session_order(
    preferred: Vec<Utf16String>,
    existing: Vec<Utf16String>,
) -> Vec<Utf16String> {
    wire(session_order::merge(ids(preferred), ids(existing)))
}

#[napi(object)]
pub struct OfficeSessionOrderProjection {
    pub owned_ids: Vec<Utf16String>,
    pub order: Vec<Utf16String>,
}

#[napi]
pub fn office_recompose_session_order(
    current: Vec<Utf16String>,
    projections: Vec<OfficeSessionOrderProjection>,
    preferred: Option<Vec<Utf16String>>,
) -> Vec<Utf16String> {
    wire(session_order::recompose(
        ids(current),
        projections.into_iter().map(|entry| Projection {
            owned: ids(entry.owned_ids),
            order: ids(entry.order),
        }),
        preferred.map(ids),
    ))
}
