//! Sizing of the attached client, including the desktop's active claims.
use super::window::Window;
use reverie_contracts::terminal_lane_v1::{AttachmentReply, Refusal, RequestId};
use reverie_core::{
    session_terminal::sizing::{Dimensions, TerminalSizing, Viewport},
    worker_launch::TerminalSize,
};
use reverie_host::terminal_pty::TerminalIo;
use std::{
    sync::{Mutex, PoisonError},
    time::Instant,
};

pub(super) struct Claims {
    clock: Instant,
    claims: Mutex<TerminalSizing>,
}

impl Default for Claims {
    fn default() -> Self {
        Self {
            clock: Instant::now(),
            claims: Mutex::default(),
        }
    }
}

pub(super) struct Geometry {
    size: TerminalSize,
    pub(super) window: Window,
}

impl Geometry {
    pub(super) fn new(size: TerminalSize, window: Window) -> Self {
        Self { size, window }
    }

    pub(super) fn resize(
        &mut self,
        terminal: &TerminalIo,
        claims: &Claims,
        requested: TerminalSize,
        viewport: Viewport,
        force: bool,
        view: Option<RequestId>,
    ) -> Result<AttachmentReply, Refusal> {
        let wanted = claims.update(|state, now| {
            state.target(
                dimensions(requested),
                Some(dimensions(self.size)),
                viewport,
                force || self.window.needs_confirmation(view),
                now,
            )
        });
        if wanted.is_some() {
            self.size = self.window.apply(terminal, requested, view)?;
        }
        Ok(self.report())
    }

    pub(super) fn desktop_activity(
        &mut self,
        terminal: &TerminalIo,
        claims: &Claims,
    ) -> Result<AttachmentReply, Refusal> {
        if let Some(size) = claims.update(TerminalSizing::desktop_activity) {
            let cols = u16::try_from(size.cols).map_err(|_| Refusal::INVALID)?;
            let rows = u16::try_from(size.rows).map_err(|_| Refusal::INVALID)?;
            self.size = self.window.apply(
                terminal,
                TerminalSize::try_new(cols, rows).map_err(|_| Refusal::INVALID)?,
                None,
            )?;
        }
        Ok(self.report())
    }

    pub(super) fn report(&self) -> AttachmentReply {
        AttachmentReply::Sized {
            cols: self.size.cols(),
            rows: self.size.rows(),
        }
    }
}

impl Claims {
    pub(super) fn connected(&self, id: u64, connected: bool) {
        self.update(|state, now| {
            if connected {
                state.desktop_connected(id, now);
            } else {
                state.desktop_disconnected(id);
            }
        });
    }

    pub(super) fn clear(&self) {
        self.update(|state, _| state.clear_desktop_connections());
    }

    fn update<T>(&self, update: impl FnOnce(&mut TerminalSizing, f64) -> T) -> T {
        let mut claims = self.claims.lock().unwrap_or_else(PoisonError::into_inner);
        update(&mut claims, self.clock.elapsed().as_secs_f64() * 1000.0)
    }
}

pub(super) fn dimensions(size: TerminalSize) -> Dimensions {
    Dimensions {
        cols: u32::from(size.cols()),
        rows: u32::from(size.rows()),
    }
}
