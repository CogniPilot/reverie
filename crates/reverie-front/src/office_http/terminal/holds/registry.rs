use super::super::registry::{LivePanes, LiveRegistration};
use super::{Observation, Selection};
use reverie_core::{
    session_terminal::{
        PanePlacement, SessionTerminal,
        input::{InputIdentity, InputObject, InputPane, InputProtocol},
        provider::{Claim, Decision, Reading, ScreenEvidence, Step},
    },
    terminal_input_receipts::InputSubject,
    terminal_pane::Liveness,
};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Eq, PartialEq)]
pub(in crate::office_http::terminal) enum ProviderAuthority {
    Running,
    Reconciled(InputSubject),
}

#[derive(Default)]
pub(in crate::office_http::terminal) struct Recoveries {
    sessions: HashMap<String, Session>,
    pub(in crate::office_http::terminal) panes: LivePanes,
    mux: InputObject,
}

struct Session {
    selection: Selection,
    observed: Option<LiveRegistration>,
    terminal: SessionTerminal,
    pending: Option<Arc<()>>,
}

impl Session {
    fn new(selection: Selection) -> Self {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        terminal.replace_provider_hold(selection.saved.provider);
        Self {
            selection,
            observed: None,
            terminal,
            pending: None,
        }
    }

    fn observation(&mut self, identity: Option<InputIdentity>) -> Observation {
        let live = identity.is_some();
        let presence = if live {
            self.terminal.provider_presence(identity)
        } else {
            None
        };
        Observation {
            live,
            presence,
            last: self.terminal.last_provider_check(),
        }
    }
}

impl Recoveries {
    pub(in crate::office_http::terminal) fn provider_authority(
        &mut self,
        id: &str,
        selection: &Selection,
        pane: &LiveRegistration,
    ) -> Option<ProviderAuthority> {
        if selection.binding.as_ref()? != &pane.binding {
            return None;
        }
        self.panes.input(id, pane)?;
        if selection.saved.provider.is_none() {
            self.fence_selection(id, selection);
            return Some(ProviderAuthority::Running);
        }
        self.status(id, selection, Some(pane), true).presence?;
        let identity = self.identity(id, pane)?;
        let session = self.sessions.get_mut(id)?;
        Some(ProviderAuthority::Reconciled(
            session.terminal.capture_input(Some(identity)),
        ))
    }

    pub(super) fn remove(&mut self, id: &str) {
        self.sessions.remove(id);
    }

    pub(super) fn has_presence(&mut self, id: &str, selection: &Selection) -> bool {
        self.fence_selection(id, selection);
        self.sessions
            .get(id)
            .is_some_and(|slot| slot.terminal.has_provider_presence())
    }

    pub(super) fn begin(&mut self, id: &str, selection: &Selection) -> Arc<()> {
        let session = self
            .sessions
            .entry(id.to_owned())
            .or_insert_with(|| Session::new(selection.clone()));
        let ticket = Arc::new(());
        session.pending = Some(Arc::clone(&ticket));
        ticket
    }

    fn fence_selection(&mut self, id: &str, selection: &Selection) {
        if self
            .sessions
            .get(id)
            .is_some_and(|slot| slot.selection != *selection)
        {
            self.remove(id);
        }
    }

    pub(super) fn status(
        &mut self,
        id: &str,
        selection: &Selection,
        pane: Option<&LiveRegistration>,
        probed: bool,
    ) -> Observation {
        self.fence_selection(id, selection);
        let Some(session) = self.sessions.get(id) else {
            return Observation::default();
        };
        if probed && session.observed.as_ref() != pane {
            self.remove(id);
            return Observation::default();
        }
        let identity = pane.and_then(|pane| self.identity(id, pane));
        self.sessions
            .get_mut(id)
            .map_or_else(Observation::default, |session| {
                session.observation(identity)
            })
    }

    pub(super) fn finish(
        &mut self,
        id: &str,
        selection: &Selection,
        ticket: &Arc<()>,
        claim: Claim,
        pane: Option<LiveRegistration>,
    ) -> Option<(Observation, Decision)> {
        let session = self.sessions.get_mut(id)?;
        if !session
            .pending
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, ticket))
        {
            return None;
        }
        session.pending = None;
        if pane
            .as_ref()
            .is_some_and(|pane| self.panes.input(id, pane).is_none())
        {
            return None;
        }
        self.fence_selection(id, selection);
        self.sessions
            .entry(id.to_owned())
            .or_insert_with(|| Session::new(selection.clone()));
        if claim != Claim::Withdraw {
            self.publish_observation(id, pane)?;
        }
        let identity = (claim != Claim::Withdraw)
            .then(|| self.identity(id, self.sessions.get(id)?.observed.as_ref()?))
            .flatten();
        let session = self.sessions.get_mut(id)?;
        let decision =
            match session
                .terminal
                .begin_provider_check(claim, false, false, identity.clone())
            {
                Step::Done(decision) => decision,
                Step::Read(check) => {
                    let reading = session.selection.binding.as_ref().map(|binding| Reading {
                        before: Liveness::Live(binding.pid),
                        after: Liveness::Live(binding.pid),
                        // Pane identity verifies the target. Automatic provider screen evidence
                        // needs the installed CLI's recognizer.
                        screen: ScreenEvidence::None,
                    });
                    session
                        .terminal
                        .finish_provider_check(&check, identity.clone(), reading)
                }
            };
        Some((session.observation(identity), decision))
    }

    fn publish_observation(&mut self, id: &str, pane: Option<LiveRegistration>) -> Option<()> {
        let session = self.sessions.get_mut(id)?;
        if session.observed != pane {
            session.terminal.reset_pane(false);
            session.observed = pane;
        }
        Some(())
    }

    fn identity(&self, id: &str, pane: &LiveRegistration) -> Option<InputIdentity> {
        let binding = &pane.binding;
        let session_id: Vec<_> = id.encode_utf16().collect();
        let row = self.panes.input(id, pane)?;
        let owner = binding.owner().map(<[u16]>::to_vec);
        Some(InputIdentity {
            workspace_epoch: 0,
            mode: Vec::new(),
            owner: owner.clone(),
            protocol: InputProtocol::default(),
            mux: Some(self.mux.clone()),
            pane: Some(InputPane {
                row: row.clone(),
                session_id: Some(session_id),
                mux_name: Some(binding.mux_name.encode_utf16().collect()),
                pid: Some(f64::from(binding.pid)),
                owner,
                registration: Some(pane.identity.clone()),
            }),
            pty: None,
            registered: true,
        })
    }
}
