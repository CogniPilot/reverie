//! Which CLI modes an expert record may name, as far as this Office can tell.
//!
//! The console asks its CLI registry: the shipped catalogue merged with the owner's `clis.json`.
//! That registry and its entry schema are still TypeScript. A shipped mode is always in it. For
//! every other mode the console's own verdict is used: it publishes the custom ids that passed
//! its entry schema, bound to the exact `clis.json` it judged (`cli_registry::qualified`). While
//! that verdict is for the file now on disk, a listed mode is known and any other is unknown, as
//! in the console. Without a current verdict a mode that is not a key of `clis.json` is still
//! unknown, and a key of it is refused as unqualified instead of being guessed either way.
use super::check::same;
use crate::{cli_registry, error::Result};
use reverie_contracts::js_json::Object;
use std::path::Path;

/// The ids of `STOCK_CLIS` in `apps/web/src/config/cli-registry/stock.ts`.
const SHIPPED: [&str; 11] = [
    "claude",
    "shell",
    "opencode",
    "codex",
    "gemini",
    "antigravity",
    "pi",
    "grok",
    "deepseek",
    "omp",
    "hands",
];

pub(super) enum Mode {
    Known,
    Unknown,
    Unqualified,
}

#[derive(Clone)]
pub(super) struct Modes {
    /// The owner's entries, or none when `clis.json` could not be read as the store reads it.
    custom: Option<Object>,
    /// The custom ids the console's schema accepted in the `clis.json` now on disk, when known.
    qualified: Option<Vec<String>>,
}

impl Modes {
    pub(super) fn installed(root: &Path) -> Self {
        Self {
            custom: read(root).ok(),
            qualified: cli_registry::qualified(root),
        }
    }

    pub(super) fn check(&self, mode: &[u16]) -> Mode {
        if SHIPPED.iter().any(|id| same(mode, id)) {
            return Mode::Known;
        }
        if let Some(qualified) = &self.qualified {
            return if qualified.iter().any(|id| same(mode, id)) {
                Mode::Known
            } else {
                Mode::Unknown
            };
        }
        match &self.custom {
            Some(entries) if entries.get_units(mode).is_none() => Mode::Unknown,
            _ => Mode::Unqualified,
        }
    }

    #[cfg(test)]
    pub(super) fn shipped() -> Self {
        Self {
            custom: Some(Object::default()),
            qualified: None,
        }
    }
}

fn read(root: &Path) -> Result<Object> {
    Ok(cli_registry::overrides(root)?.unwrap_or_default())
}
