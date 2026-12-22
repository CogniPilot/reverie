//! Native Office layout records with the console's projection callback.
use napi::bindgen_prelude::{Function, Utf16String};
use napi_derive::napi;
use reverie_store::main_state::tab_layout::state::{Layouts, validate_updates};
use std::cell::RefCell;

#[napi]
pub struct OfficeTabLayouts(RefCell<Layouts>);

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
    pub fn project(
        &self,
        updates: String,
        project: Function<'_, String, String>,
    ) -> napi::Result<String> {
        let updates = validate_updates(&updates).map_err(napi::Error::from_reason)?;
        let (revision, order) = {
            let layouts = self.0.borrow();
            (
                layouts.revision(),
                layouts.order().unwrap_or_else(|| "[]".into()),
            )
        };
        let projected = project.call(order)?;
        self.0
            .borrow_mut()
            .project(revision, updates, &projected)
            .map_err(napi::Error::from_reason)
    }
}
