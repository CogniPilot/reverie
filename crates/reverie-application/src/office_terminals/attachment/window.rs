//! The viewer PTY and the pinned tmux window have separate sizes. Keep one
//! pending window change per attachment and confirm it off the console thread.
use super::{Ended, Projection, Scope, Target};
use reverie_contracts::terminal_lane_v1::{Refusal, Registration, RequestId};
use reverie_core::{session_terminal::sizing::Dimensions, worker_launch::TerminalSize};
use reverie_host::{
    terminal_pty::TerminalIo,
    tmux_observation::{pane_dimensions, registered_live_pane, start_resize},
};
use std::sync::Arc;
use tokio::sync::watch;

pub(super) struct Window {
    scope: Scope,
    changes: watch::Sender<Option<Arc<Change>>>,
}

struct Change {
    target: Target,
    registration: Registration,
    view: Option<RequestId>,
    size: Dimensions,
    result: watch::Sender<Option<Result<(), Refusal>>>,
}

pub(super) struct Confirmation(watch::Receiver<Option<Result<(), Refusal>>>);

impl Confirmation {
    pub(super) async fn wait(mut self) -> Result<(), Refusal> {
        self.0
            .wait_for(Option::is_some)
            .await
            .map_err(|_| Refusal::REPLACED)?
            .clone()
            .ok_or(Refusal::UNKNOWN)?
    }
}

struct Driver {
    scope: Scope,
    display: Arc<Projection>,
    ended: watch::Receiver<Option<Ended>>,
    changes: watch::Receiver<Option<Arc<Change>>>,
}

impl Window {
    pub(super) fn new(
        scope: Scope,
        display: Arc<Projection>,
        ended: watch::Receiver<Option<Ended>>,
    ) -> Self {
        let (changes, incoming) = watch::channel(None);
        let driver = Driver {
            scope: scope.clone(),
            display,
            ended,
            changes: incoming,
        };
        tokio::spawn(driver.run());
        Self { scope, changes }
    }

    pub(super) fn apply(
        &self,
        terminal: &TerminalIo,
        requested: TerminalSize,
        view: Option<RequestId>,
    ) -> Result<TerminalSize, Refusal> {
        self.scope
            .with_target(false, |session, target| {
                let actual = terminal.resize(requested).map_err(|_| Refusal::UNKNOWN)?;
                let change = Change {
                    target,
                    registration: session.registration.clone(),
                    view,
                    size: super::sizing::dimensions(actual),
                    result: watch::channel(None).0,
                };
                self.changes.send_replace(Some(Arc::new(change)));
                Ok(actual)
            })
            .ok_or(Refusal::REPLACED)?
    }

    pub(super) fn pending(&self) -> Option<Confirmation> {
        self.changes
            .borrow()
            .as_ref()
            .map(|change| Confirmation(change.result.subscribe()))
    }

    pub(super) fn needs_confirmation(&self, view: Option<RequestId>) -> bool {
        self.changes.borrow().as_ref().is_none_or(|change| {
            change.view != view || matches!(*change.result.borrow(), Some(Err(_)))
        })
    }
}

impl Driver {
    async fn run(mut self) {
        while self.changes.changed().await.is_ok() {
            let current = self.changes.borrow_and_update().clone();
            if let Some(change) = current {
                let result = self.resize(&change).await;
                change.result.send_replace(Some(result));
            }
        }
    }

    /// Recheck the exact recording, registration and requested size at
    /// dispatch and after readback. No lock survives an await.
    fn current<T>(&self, change: &Change, run: impl FnOnce() -> T) -> Option<T> {
        let admitted = || {
            self.scope
                .with_target(false, |session, target| {
                    let selected = self.changes.borrow();
                    (self.changes.has_changed().is_ok()
                        && selected
                            .as_deref()
                            .is_some_and(|latest| std::ptr::eq(change, latest))
                        && self.ended.borrow().is_none()
                        && change.registration == session.registration
                        && change.target == target)
                        .then(run)
                })
                .flatten()
        };
        match change.view {
            Some(view) => self.display.with_view(view, admitted).flatten(),
            None => admitted(),
        }
    }

    async fn resize(&self, change: &Change) -> Result<(), Refusal> {
        let target = &change.target;
        let socket = &target.socket;
        let pane = registered_live_pane(socket, target.name.as_str(), target.pane)
            .await
            .ok_or(Refusal::REPLACED)?;
        let issued = self
            .current(change, || start_resize(socket, &pane, change.size))
            .ok_or(Refusal::REPLACED)?
            .ok_or(Refusal::UNAVAILABLE)?;
        if !issued.confirmed().await
            || pane_dimensions(socket, &pane).await != Some(change.size)
            || !pane.processes_current().await
        {
            return Err(Refusal::UNKNOWN);
        }
        self.current(change, || ()).ok_or(Refusal::REPLACED)
    }
}
