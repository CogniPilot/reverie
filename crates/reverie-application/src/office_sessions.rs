//! One answer to "is this session open in the Office, what is it called and does it take
//! chat". Membership, joins and coordinator appointment ask the same question.
use reverie_host::tmux_observation::{RegisteredPane, office_socket_name, registered_live_pane};
use reverie_store::office_sessions::{SavedOfficeSessions, SavedSeat};
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

pub mod attachments;
pub mod composer_sweep;
#[cfg(target_os = "linux")]
pub mod console_terminal;
pub mod controls;
pub mod conversation;
pub mod creation;
pub mod deletion;
pub mod dialog_watch;
pub mod graph;
pub mod history_index;
pub mod laptop_reconnect;
pub mod pane_activity;
pub mod pane_waits;
pub mod reboot_offer;
pub mod reboot_panes;
pub mod reboot_request;
pub mod run_summaries;
pub mod runtime;
pub mod settings_restore;
pub mod state_writes;
pub mod subagent_descriptions;
pub mod subagent_monitor;
pub mod subagent_stop;
pub mod subagent_transcript;
pub mod terminal_timing;
pub mod transcripts;
pub mod unified;
pub mod viewer_restore;
pub mod waits;

/// A saved session whose registered pane was seen alive, with the saved documents unchanged
/// around that reading. This is an observation and carries no authority over the terminal.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub saved: SavedSeat,
    pub pane: RegisteredPane,
}

impl Seat {
    /// The name the console knows the session by.
    pub fn name(&self) -> &str {
        &self.saved.name
    }

    pub fn mode(&self) -> &str {
        &self.saved.mode
    }

    /// Room messages may be typed into this pane: it runs an agent that takes typed chat.
    pub fn accepts_chat(&self) -> bool {
        self.saved.chat.accepts_chat()
    }

    /// The agent reads its chat through the API and nothing is typed into its pane.
    pub fn polls_chat(&self) -> bool {
        self.saved.chat.polls_chat()
    }
}

/// The saved documents could not be read, so there is no answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unavailable;

/// Read one session for a caller already on a blocking thread of the Office runtime, such
/// as a chat writer's admission closure. `None` is a session that is not open: unsaved,
/// retired, without a live pane, or changed while it was read.
pub fn observe_seat(root: &Path, session: &str) -> Result<Option<Seat>, Unavailable> {
    let read = || {
        SavedOfficeSessions::read(root)
            .map(|sessions| sessions.seat(session))
            .map_err(|_| Unavailable)
    };
    let Some(saved) = read()? else {
        return Ok(None);
    };
    let pane = Handle::current().block_on(registered_live_pane(
        &office_socket_name(),
        &saved.binding.mux_name,
        saved.binding.pid,
    ));
    let current = read()?.as_ref() == Some(&saved);
    Ok(pane.filter(|_| current).map(|pane| Seat { saved, pane }))
}

/// [`observe_seat`] for an asynchronous route.
pub async fn seat(root: PathBuf, session: String) -> Result<Option<Seat>, Unavailable> {
    tokio::task::spawn_blocking(move || observe_seat(&root, &session))
        .await
        .map_err(|_| Unavailable)?
}
