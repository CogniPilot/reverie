//! The Office's sessions as its saved documents describe them. A session is listed only with
//! the caller's reading of its tmux pane, and nothing here grants authority over a terminal.
pub mod launch_source;
pub mod lifecycle_audit;
pub mod restore;
mod row;

use crate::{
    chat_retired, cli_registry,
    error::Result,
    main_state,
    mux_metadata::{SavedMuxSessions, SavedPaneBinding},
    plan_allocations::object,
};
use reverie_contracts::{
    js_json::{Object, Value},
    provider_launch::LaunchHistory,
};
use reverie_core::{
    office_sessions::{ChatDelivery, CustomCli},
    terminal_pane::{PaneExits, PaneRow},
    terminal_reconcile::{TrackedSession, reconcile},
};
use std::{collections::HashSet, path::Path};

/// One reading of the terminal registry, the saved sessions, the CLI registry and the
/// retirement ledger.
pub struct SavedOfficeSessions {
    mux: SavedMuxSessions,
    saved: Object,
    launches: Option<LaunchHistory>,
    clis: Option<Object>,
    retired: HashSet<String>,
}

/// What one reading of the Office's tmux server adds to the saved documents.
pub struct Observation<'a> {
    pub panes: &'a [PaneRow],
    /// Dead panes this Office process has seen, with when it first saw each.
    pub exits: &'a PaneExits,
    pub now: f64,
    pub worker_socket: bool,
}

/// A saved session the caller may confirm against its live pane.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedSeat {
    pub binding: SavedPaneBinding,
    pub name: String,
    pub mode: String,
    pub chat: ChatDelivery,
}

impl SavedOfficeSessions {
    pub fn read(root: &Path) -> Result<Self> {
        let mux = SavedMuxSessions::read(root)?;
        let (saved, launches) = match main_state::saved_state(root)? {
            Some(state) => (state.sessions, state.launches),
            None => (Object::default(), Some(LaunchHistory::default())),
        };
        Ok(Self {
            mux,
            saved,
            launches,
            // The console ignores a registry file it cannot trust and keeps the shipped CLIs.
            clis: cli_registry::overrides(root).ok().flatten(),
            retired: chat_retired::retired_ids(root)?,
        })
    }

    /// No terminal is saved, so no session can be open.
    pub fn is_empty(&self) -> bool {
        self.mux.rows().next().is_none()
    }

    /// The sessions the console would list: every saved terminal whose tmux session reports a
    /// pane, in registry order, except the retired view of a moved plan's source.
    pub fn listing(&self, seen: &Observation<'_>) -> Vec<Object> {
        let saved = self
            .mux
            .rows()
            .filter_map(|(id, mux)| {
                let name = String::from_utf16(row::units(mux, "muxName")?).ok()?;
                Some((String::from_utf16(id).ok()?, name, mux))
            })
            .collect::<Vec<_>>();
        let tracked = saved
            .iter()
            .map(|(id, mux_name, _)| TrackedSession { id, mux_name })
            .collect::<Vec<_>>();
        reconcile(&tracked, seen.panes)
            .tracked
            .iter()
            .zip(&saved)
            .filter_map(|(observed, (id, mux_name, mux))| {
                let live = row::Live {
                    pid: observed.pid?,
                    exit: seen.exits.get(mux_name).map(|seen| seen.exit),
                    now: seen.now,
                    worker_socket: seen.worker_socket,
                };
                self.row(id, mux, &live)
            })
            .collect()
    }

    /// The saved facts of one session that has a local pane binding.
    pub fn seat(&self, id: &str) -> Option<SavedSeat> {
        let binding = self.mux.pane_binding(id)?;
        let mux = self.mux.row(id)?;
        let saved = self.saved_session(id);
        if saved.is_some_and(row::retired_plan_source) {
            return None;
        }
        let mode = row::mode(mux);
        Some(SavedSeat {
            binding,
            name: row::name(saved, Some(mux)),
            chat: self.chat(&mode),
            mode,
        })
    }

    /// The name the console knows a session by: the saved name, else the name or tmux name of
    /// its terminal.
    pub fn name(&self, id: &str) -> Option<String> {
        let name = row::name(self.saved_session(id), self.mux.row(id));
        (!name.is_empty()).then_some(name)
    }

    fn row(&self, id: &str, mux: &Object, live: &row::Live) -> Option<Object> {
        let empty = Object::default();
        let saved = self.saved_session(id).unwrap_or(&empty);
        if row::retired_plan_source(saved) {
            return None;
        }
        let units = id.encode_utf16().collect::<Vec<_>>();
        let facts = row::Facts {
            id,
            saved,
            mux,
            launch_held: self
                .launches
                .as_ref()
                .is_none_or(|history| history.holds(&units)),
            retired: self.retired.contains(id),
        };
        Some(row::build(&facts, live))
    }

    fn saved_session(&self, id: &str) -> Option<&Object> {
        object(self.saved.get(id))
    }

    fn chat(&self, mode: &str) -> ChatDelivery {
        let custom = self
            .clis
            .as_ref()
            .and_then(|clis| object(clis.get(mode)))
            .map(|entry| CustomCli {
                agent: row::is_text(entry, "kind", "agent"),
                polls: object(entry.get("capabilities"))
                    .is_some_and(|caps| row::is_text(caps, "chatDelivery", "poll")),
                accepts_chat: entry.get("acceptsChat") == Some(&Value::Bool(true)),
            });
        ChatDelivery::of(mode, custom)
    }
}

/// A session's name from the saved documents alone, for a caller that needs no other fact.
pub fn session_name(root: &Path, id: &str) -> Result<Option<String>> {
    let mux = SavedMuxSessions::read(root)?;
    let saved = main_state::sessions(root)?.unwrap_or_default();
    let name = row::name(object(saved.get(id)), mux.row(id));
    Ok((!name.is_empty()).then_some(name))
}

#[cfg(test)]
mod tests;
