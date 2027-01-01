//! Take one ordered snapshot of the recovered local workspaces. The settings
//! preference and the bounded filesystem probe may both yield to other users.
use super::{Effect, Entry, Id, LiveSessions, Recovery, SessionRegistration, Turn};
use crate::live_sessions::terminal_scope::TerminalScope;
use indexmap::IndexMap;

pub struct RecoveredWorkspace {
    path: Id,
    grants: Vec<Grant>,
    turn: Turn<Effect>,
}

struct Grant {
    registration: SessionRegistration,
    terminal: TerminalScope,
}

impl Grant {
    fn current(&self, live: &LiveSessions) -> bool {
        let Some(id) = live.registered_id(&self.registration) else {
            return false;
        };
        !live.cleanup_pending(id)
            && selected(live, id).is_some_and(|(_, active)| self.terminal.same(&active))
    }
}

fn selected<'a>(live: &'a LiveSessions, id: &[u16]) -> Option<(&'a Id, TerminalScope)> {
    let session = &live.indices.get(id)?.session;
    let origin = session.origin();
    if origin.remote || origin.docker_hooks == Some(false) {
        return None;
    }
    let path = origin
        .working_dir
        .as_ref()
        .filter(|path| !path.is_empty())?;
    Some((path, session.terminal_source.try_borrow().ok()?.claude()?))
}

impl Recovery {
    fn hooking(&self, turn: &Turn<Effect>, live: &LiveSessions) -> bool {
        turn.effect() == Effect::Hooks
            && turn.reply().is_none()
            && self
                .pending
                .as_ref()
                .is_some_and(|current| current.same(turn))
            && self.recovered(live)
    }

    pub fn hook_workspaces(
        &mut self,
        turn: &Turn<Effect>,
        live: &LiveSessions,
    ) -> Vec<RecoveredWorkspace> {
        if self.hooks_taken || !self.hooking(turn, live) {
            return Vec::new();
        }
        self.hooks_taken = true;
        let mut selected_paths: IndexMap<Id, Vec<Grant>> = IndexMap::new();
        for row in &self.rows {
            let id = match row {
                Entry::Existing(original) => original.id.as_slice(),
                Entry::Restore(slot) => slot.id(),
                Entry::Excluded(_) | Entry::Held => continue,
            };
            if let Some((path, terminal)) = selected(live, id)
                && let Some(registration) = live.capture_registration(id.to_vec())
            {
                selected_paths.entry(path.clone()).or_default().push(Grant {
                    registration,
                    terminal,
                });
            }
        }
        selected_paths
            .into_iter()
            .map(|(path, grants)| RecoveredWorkspace {
                path,
                grants,
                turn: turn.clone(),
            })
            .collect()
    }
}

impl RecoveredWorkspace {
    pub fn path(&self) -> &[u16] {
        &self.path
    }

    pub fn current(&self, recovery: &Recovery, live: &LiveSessions) -> bool {
        recovery.hooking(&self.turn, live) && self.grants.iter().any(|grant| grant.current(live))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        live_sessions::{SessionIdentity, SessionOrigin, SessionSubject},
        session_terminal::{PanePlacement, SessionTerminal, runtime::Runtime},
    };
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn one_hook_per_workspace_follows_only_the_original_eligible_terminals() {
        let mut live = LiveSessions::default();
        let mut bindings = Vec::new();
        let mut survivors = Vec::new();
        for (id, path, remote, docker_hooks, mode) in [
            (1, 7, false, None, "claude"),
            (2, 7, false, Some(true), "claude"),
            (3, 8, true, None, "claude"),
            (4, 9, false, Some(false), "claude"),
            (5, 10, false, None, "shell"),
            (6, 11, false, None, "claude"),
        ] {
            let origin = SessionOrigin {
                working_dir: Some(vec![path]),
                remote,
                docker_hooks,
                ..Default::default()
            };
            let session = SessionIdentity::new(vec![id], origin, None, Rc::default());
            let runtime = Rc::new(RefCell::new(Runtime::new(
                mode.encode_utf16().collect(),
                false,
                None,
            )));
            let terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
            let (subject, hooks) =
                SessionSubject::with_provider(Rc::clone(&session), runtime, &terminal);
            live.register(session, false).unwrap();
            bindings.push((subject, hooks));
            survivors.push(vec![id]);
        }
        let mut recovery =
            Recovery::begin(&mut live, &survivors, &survivors, |_| unreachable!()).unwrap();
        let driver = recovery.reserve_driver().unwrap();
        let mut turns = driver.take_turns().unwrap();
        let offer = turns.next().unwrap();
        assert!(recovery.authorize(&offer, &live));
        assert!(recovery.hook_workspaces(&offer, &live).is_empty());
        assert!(offer.acknowledge(true));
        let hooks = turns.next().unwrap();
        assert!(recovery.authorize(&hooks, &live));
        let workspaces = recovery.hook_workspaces(&hooks, &live);
        assert!(recovery.hook_workspaces(&hooks, &live).is_empty());
        assert_eq!(workspaces.len(), 2);
        assert_eq!(workspaces[0].path(), &[7]);
        assert_eq!(workspaces[1].path(), &[11]);
        bindings[0].1.fence();
        assert!(workspaces[0].current(&recovery, &live));
        bindings[1].1.fence();
        assert!(!workspaces[0].current(&recovery, &live));
        assert!(workspaces[1].current(&recovery, &live));
        assert!(hooks.acknowledge(true));
        assert!(!workspaces[1].current(&recovery, &live));
    }
}
