//! Commands on the tab retained by the original session graph.
use super::Number;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum TabRequest {
    Read,
    Rename { name: Vec<u16> },
    RenameIfChanged { name: Vec<u16> },
    AutoNameTitle { title: Vec<u16>, max_units: u32 },
    SetColor { color: String },
    SetPin { pinned: bool, at: Number },
    SetImageWatcher { enabled: bool },
    SetFlickerFilter { enabled: bool },
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TabSnapshot {
    pub name: Vec<u16>,
    pub name_source: String,
    pub color: String,
    pub pinned_at: Option<Number>,
    pub image_watcher: bool,
    pub flicker_filter: bool,
}
