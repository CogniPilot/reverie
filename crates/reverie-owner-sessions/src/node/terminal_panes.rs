//! Node transport for batched terminal observations.
use super::session_terminal::OfficeTerminalSize;
use napi::bindgen_prelude::block_on;
use napi_derive::napi;
use reverie_contracts::tmux_panes;
use reverie_core::terminal_pane::{self, PaneExit};
use reverie_core::terminal_reconcile;

#[napi(object)]
pub struct OfficePaneExit {
    pub status: Option<f64>,
    pub signal: Option<f64>,
    pub at: f64,
}

impl From<PaneExit> for OfficePaneExit {
    fn from(value: PaneExit) -> Self {
        Self {
            status: value.status,
            signal: value.signal,
            at: value.at,
        }
    }
}

impl From<OfficePaneExit> for PaneExit {
    fn from(value: OfficePaneExit) -> Self {
        Self {
            status: value.status,
            signal: value.signal,
            at: value.at,
        }
    }
}

#[napi]
pub fn office_valid_local_mux_name(name: String) -> bool {
    terminal_reconcile::local_name_fragment(&name).is_some()
}

#[napi]
pub fn office_tmux_prepare_viewer_window(
    socket: String,
    name: String,
) -> Option<OfficeTerminalSize> {
    let size = block_on(reverie_host::tmux_observation::prepare_viewer_window(
        &socket, &name,
    ))?;
    Some(OfficeTerminalSize {
        cols: size.cols,
        rows: size.rows,
    })
}

#[napi]
pub fn office_tmux_available() -> bool {
    block_on(reverie_host::tmux_observation::available())
}

#[napi(object)]
pub struct OfficePaneLiveness {
    pub state: String,
    pub pid: Option<i32>,
}

pub(super) fn observed_liveness(state: &str, pid: Option<f64>) -> tmux_panes::Liveness {
    use reverie_core::terminal_pane::checked_pid;
    use tmux_panes::Liveness;
    match state {
        "live" => pid
            .and_then(checked_pid)
            .map_or(Liveness::Unreadable, Liveness::Live),
        "dead" => Liveness::Dead,
        "missing" => Liveness::Missing,
        "ambiguous" => Liveness::Ambiguous,
        _ => Liveness::Unreadable,
    }
}

#[napi]
pub fn office_read_pane_liveness(output: Option<String>, session: String) -> OfficePaneLiveness {
    use tmux_panes::Liveness;
    let (state, pid) = match tmux_panes::liveness(output.as_deref(), &session) {
        Liveness::Live(pid) => ("live", Some(pid)),
        Liveness::Dead => ("dead", None),
        Liveness::Missing => ("missing", None),
        Liveness::Ambiguous => ("ambiguous", None),
        Liveness::Unreadable => ("unreadable", None),
    };
    OfficePaneLiveness {
        state: state.to_owned(),
        pid,
    }
}

#[napi]
pub fn office_can_observe_pane_exit(
    has_mux_pane: bool,
    discovered: bool,
    remote: bool,
    docker: bool,
) -> bool {
    terminal_pane::can_observe_exit(has_mux_pane, discovered, remote, docker)
}

#[napi]
pub fn office_is_clean_pane_exit(status: Option<f64>, signaled: bool) -> bool {
    terminal_pane::is_clean_exit(status, signaled)
}
