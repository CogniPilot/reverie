//! Native Office layout records and their atomic order publication.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::tab_layout_api::{self, Outcome};
use reverie_store::main_state::{
    StaleSessionSweep,
    tab_layout::{prepare_legacy_order, preview_order, state::Layouts},
};
use std::cell::RefCell;

use super::main_state::OfficeStaleLayoutPublication;

#[napi]
pub struct OfficeTabLayouts(pub(super) RefCell<Layouts>);

impl OfficeTabLayouts {
    pub(super) fn commit_stale(
        &self,
        publication: OfficeStaleLayoutPublication,
        sweep: &StaleSessionSweep,
    ) -> napi::Result<String> {
        self.0
            .borrow_mut()
            .commit_stale(&publication.layouts, &publication.projection, sweep)
            .map_err(napi::Error::from_reason)
    }
}

#[napi]
impl OfficeTabLayouts {
    #[napi(constructor)]
    pub fn new(order: Option<String>, tabs: Option<String>) -> napi::Result<Self> {
        Layouts::read(order.as_deref(), tabs.as_deref())
            .map(|layouts| Self(RefCell::new(layouts)))
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn order(&self) -> Option<String> {
        self.0.borrow().order()
    }

    #[napi]
    pub fn tabs(&self) -> Option<String> {
        self.0.borrow().tabs()
    }

    #[napi]
    pub fn owner(&self, owner: Utf16String) -> Option<String> {
        self.0.borrow().owner(&owner)
    }

    #[napi]
    pub fn replace_order(&self, order: Option<String>) -> napi::Result<()> {
        self.0
            .borrow_mut()
            .replace_order(order.as_deref())
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn replace_tabs(&self, tabs: Option<String>) -> napi::Result<()> {
        self.0
            .borrow_mut()
            .replace_tabs(tabs.as_deref())
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn insert(&self, owner: Utf16String, layout: String) -> napi::Result<()> {
        self.0
            .borrow_mut()
            .insert(owner.to_vec(), &layout)
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn commit(&self, layouts: String, publication: String) -> napi::Result<String> {
        self.0
            .borrow_mut()
            .commit(&layouts, &publication)
            .map_err(napi::Error::from_reason)
    }
}

#[napi]
pub fn office_preview_tab_layout_order(order: String, publication: String) -> napi::Result<String> {
    preview_order(&order, &publication).map_err(napi::Error::from_reason)
}

#[napi(object, object_from_js = false)]
pub struct OfficeTabLayoutHttp {
    pub path: String,
    pub order_path: String,
    pub body_limit: u32,
    pub selection: String,
    pub project: String,
}

#[napi]
pub fn office_tab_layout_http() -> OfficeTabLayoutHttp {
    OfficeTabLayoutHttp {
        path: tab_layout_api::PATH.into(),
        order_path: tab_layout_api::ORDER_PATH.into(),
        body_limit: tab_layout_api::BODY_LIMIT,
        selection: tab_layout_api::SELECTION.into(),
        project: tab_layout_api::PROJECT.into(),
    }
}

#[napi]
pub fn office_decode_tab_layout_write(body: String) -> napi::Result<String> {
    tab_layout_api::decode_write(&body).map_err(napi::Error::from_reason)
}

#[napi(object, object_from_js = false)]
pub struct OfficeTabLayoutReply {
    pub status: u16,
    pub body: String,
}

#[napi]
pub fn office_tab_layout_reply(
    outcome: String,
    payload: String,
) -> napi::Result<OfficeTabLayoutReply> {
    let reply = Outcome::parse(&outcome)
        .and_then(|outcome| outcome.reply(&payload))
        .ok_or_else(|| napi::Error::from_reason("invalid tab layout outcome"))?;
    Ok(OfficeTabLayoutReply {
        status: reply.status,
        body: reply.body,
    })
}

#[napi]
pub fn office_prepare_legacy_session_order(request: String) -> napi::Result<String> {
    prepare_legacy_order(&request).map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_decode_legacy_session_order(body: String) -> napi::Result<String> {
    tab_layout_api::decode_order(&body).map_err(napi::Error::from_reason)
}
