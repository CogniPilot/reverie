//! Process-local input authority over a live session observation.
use crate::{terminal_input_receipts::InputSubject, terminal_registry::MuxRegistration};
use std::sync::Arc;

pub mod mux;

/// Opaque identity of one runtime object supplied by the application adapter.
#[derive(Clone, Default)]
pub struct InputObject(Arc<()>);

impl PartialEq for InputObject {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct InputProtocol {
    pub requires_empty_composer: bool,
    pub shell_key_guard: bool,
    pub key_burst_max_chars: Option<u32>,
}

#[derive(Clone, PartialEq)]
pub struct InputPane {
    pub row: InputObject,
    pub registration: Option<MuxRegistration>,
    pub session_id: Option<Vec<u16>>,
    pub mux_name: Option<Vec<u16>>,
    pub pid: Option<f64>,
    pub owner: Option<Vec<u16>>,
}

#[derive(Clone, PartialEq)]
pub struct InputIdentity {
    pub workspace_epoch: u64,
    pub mode: Vec<u16>,
    pub owner: Option<Vec<u16>>,
    pub protocol: InputProtocol,
    pub mux: Option<InputObject>,
    pub pane: Option<InputPane>,
    pub pty: Option<InputObject>,
    /// The adapter observed the same pane object in its live mux registry.
    pub registered: bool,
}

impl InputIdentity {
    pub(super) fn provider_pane(&self) -> Option<&InputPane> {
        let pane = self.pane.as_ref()?;
        (self.registered
            && self.mux.is_some()
            && pane.owner == self.owner
            && pane.session_id.is_some()
            && pane.mux_name.is_some())
        .then_some(pane)
    }

    fn admitted(mut self) -> Option<Self> {
        if self.mux.is_none() {
            return Some(self);
        }
        if !self.registered
            || self
                .pane
                .as_ref()
                .is_some_and(|pane| pane.owner != self.owner)
        {
            return None;
        }
        if self.pane.is_some() {
            // An attached viewer may be replaced independently of its mux pane.
            self.pty = None;
        }
        Some(self)
    }
}

/// The session owns the current receipt subject. An observed change rotates it permanently.
#[derive(Default)]
pub struct InputAuthority {
    identity: Option<InputIdentity>,
    subject: InputSubject,
}

impl InputAuthority {
    /// Raw input belongs to a single client installation. A mux receipt
    /// belongs to the pane even while its viewer is disconnected.
    pub(super) fn client_changed(&mut self) {
        if self
            .identity
            .as_ref()
            .is_some_and(|old| old.mux.is_none() || old.pane.is_none())
        {
            self.revoke();
        }
    }

    pub(super) fn revoke(&mut self) {
        self.identity = None;
        self.subject = InputSubject::default();
    }

    pub fn capture(&mut self, identity: Option<InputIdentity>) -> InputSubject {
        self.observe(identity);
        self.subject.clone()
    }

    pub fn current(&mut self, original: &InputSubject, identity: Option<InputIdentity>) -> bool {
        if self.subject != *original {
            return false;
        }
        self.observe(identity);
        self.identity.is_some() && self.subject == *original
    }

    fn observe(&mut self, identity: Option<InputIdentity>) {
        let next = identity.and_then(InputIdentity::admitted);
        if next.is_none() || next != self.identity {
            self.subject = InputSubject::default();
        }
        self.identity = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_registry::{MuxPaneObservation, MuxRegistry};

    fn direct(owner: u16, pty: Option<InputObject>) -> InputIdentity {
        InputIdentity {
            workspace_epoch: 1,
            mode: vec![1],
            owner: Some(vec![owner]),
            protocol: InputProtocol::default(),
            mux: None,
            pane: None,
            pty,
            registered: false,
        }
    }

    #[test]
    fn previously_observed_owner_and_pty_changes_cannot_revive_a_subject() {
        let mut authority = InputAuthority::default();
        let pty = Some(InputObject::default());
        let original = authority.capture(Some(direct(1, pty.clone())));
        assert!(authority.current(&original, Some(direct(1, pty.clone()))));
        assert!(!authority.current(&original, Some(direct(2, pty.clone()))));
        let new = authority.capture(Some(direct(1, pty.clone())));
        assert!(new != original);
        assert!(!authority.current(&original, Some(direct(1, pty.clone()))));
        assert!(!authority.current(&new, Some(direct(1, Some(InputObject::default())))));
        assert!(!authority.current(&new, Some(direct(1, pty))));
    }

    #[test]
    fn the_same_direct_handle_cannot_revive_a_write_after_reinstallation() {
        let mut terminal = crate::session_terminal::SessionTerminal::test_mux();
        let client = direct(1, Some(InputObject::default()));
        terminal.stage_client();
        let write = terminal.capture_input(Some(client.clone()));
        assert!(terminal.admits_input(&write, Some(client.clone())));
        terminal.clear_client();
        terminal.stage_client();
        assert!(!terminal.admits_input(&write, Some(client.clone())));
        let current = terminal.capture_input(Some(client.clone()));
        terminal.stage_client();
        assert!(!terminal.admits_input(&current, Some(client)));
    }

    #[test]
    fn a_republished_pane_rotates_the_subject_even_when_its_row_and_pid_return() {
        let mut authority = InputAuthority::default();
        let mux = InputObject::default();
        let row = InputObject::default();
        let mut registry = MuxRegistry::default();
        registry.insert(vec![1], ());
        let identity = |registry: &MuxRegistry<()>, owner: u16| {
            let mut observation = direct(owner, Some(InputObject::default()));
            observation.mux = Some(mux.clone());
            observation.registered = true;
            observation.pane = Some(InputPane {
                row: row.clone(),
                registration: registry.observe(
                    &[1],
                    MuxPaneObservation {
                        name: Some(vec![2]),
                        pid: Some(30.0),
                    },
                ),
                session_id: Some(vec![1]),
                mux_name: Some(vec![2]),
                pid: Some(30.0),
                owner: Some(vec![1]),
            });
            observation
        };
        let first = authority.capture(Some(identity(&registry, 1)));
        authority.client_changed();
        assert!(authority.current(&first, Some(identity(&registry, 1))));
        registry.insert(vec![1], ());
        assert!(!authority.current(&first, Some(identity(&registry, 1))));
        let second = authority.capture(Some(identity(&registry, 1)));
        assert!(authority.current(&second, Some(identity(&registry, 1))));
        let wrong_owner = authority.capture(Some(identity(&registry, 2)));
        assert!(!authority.current(&wrong_owner, Some(identity(&registry, 2))));
        assert!(!authority.current(&second, Some(identity(&registry, 1))));
    }
}
