//! One native identity follows a live session through registration, restore and cleanup.
use super::{Id, RegisteredUsage, Revision, SessionUsage};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
pub struct SessionOrigin {
    pub working_dir: Option<Vec<u16>>,
    pub remote: bool,
    /// Local workspaces follow the Office preference. A container must opt in.
    pub docker_hooks: Option<bool>,
    pub created_at: f64,
    pub worker_attach_only: bool,
    pub history_limit: f64,
    pub parent_session_id: Option<Vec<u16>>,
}

struct Owner {
    name: Option<Id>,
    revision: Revision,
}

/// Ownership scope after the Office has admitted a caller to a route.
/// Unassigned legacy records stay private to administrators in multi-user mode.
pub struct SessionAccess(Option<Id>);

impl SessionAccess {
    pub fn for_user(multi_user: bool, admin: bool, username: Id) -> Self {
        Self((multi_user && !admin).then_some(username))
    }

    pub fn allows(&self, owner: Option<&[u16]>) -> bool {
        self.0
            .as_ref()
            .is_none_or(|username| !username.is_empty() && owner == Some(username.as_slice()))
    }
}

pub struct SessionIdentity {
    id: Id,
    origin: SessionOrigin,
    owner: RefCell<Owner>,
    restore: RefCell<Option<Rc<()>>>,
    parent_agent: RefCell<Option<Id>>,
    children: RefCell<Vec<Id>>,
    pub(super) usage: RegisteredUsage,
    pub(super) terminal_source: RefCell<super::terminal_scope::TerminalSource>,
}

/// Capturing the assignment object prevents a round trip through another
/// username from restoring a former reader's or writer's authority.
#[derive(Clone)]
pub struct Assignment {
    session: Rc<SessionIdentity>,
    owner: Revision,
}

impl Assignment {
    pub fn id(&self) -> &[u16] {
        self.session.id()
    }

    pub fn current(&self) -> bool {
        self.owner.current()
    }
}

impl SessionIdentity {
    pub(super) fn clear_children(&self) {
        self.children.borrow_mut().clear();
    }

    pub fn new(
        id: Id,
        mut origin: SessionOrigin,
        owner: Option<Id>,
        usage: RegisteredUsage,
    ) -> Rc<Self> {
        if origin.parent_session_id.as_ref() == Some(&id) {
            origin.parent_session_id = None;
        }
        Rc::new(Self {
            id,
            origin,
            owner: RefCell::new(Owner {
                name: owner,
                revision: Revision::default(),
            }),
            restore: RefCell::default(),
            parent_agent: RefCell::default(),
            children: RefCell::default(),
            terminal_source: RefCell::default(),
            usage,
        })
    }

    pub fn id(&self) -> &[u16] {
        &self.id
    }

    pub fn origin(&self) -> &SessionOrigin {
        &self.origin
    }

    pub fn owner(&self) -> Option<Id> {
        self.owner.borrow().name.clone()
    }

    pub fn owned_by(&self, owner: Option<&[u16]>) -> bool {
        self.owner.borrow().name.as_deref() == owner
    }

    pub fn set_owner(&self, owner: Option<Id>) {
        let mut selected = self.owner.borrow_mut();
        if selected.name != owner {
            selected.revision.replace();
            selected.name = owner;
        }
    }

    pub(super) fn owner_revision(&self) -> Revision {
        self.owner.borrow().revision.clone()
    }

    pub fn assignment(self: &Rc<Self>) -> Assignment {
        Assignment {
            session: Rc::clone(self),
            owner: self.owner_revision(),
        }
    }

    /// Issuing a replacement prevents a late endpoint response or pane
    /// completion from restoring an older snapshot over the selected one.
    pub fn reserve_restore(self: &Rc<Self>) -> RestoreClaim {
        let proof = Rc::new(());
        self.restore.replace(Some(Rc::clone(&proof)));
        RestoreClaim {
            assignment: self.assignment(),
            proof,
        }
    }

    pub(super) fn revoke_restore(&self) {
        self.restore.take();
    }

    pub fn parent_agent(&self) -> Option<Id> {
        self.parent_agent.borrow().clone()
    }

    pub fn set_parent_agent(&self, agent: Option<Id>) {
        self.parent_agent.replace(agent);
    }

    pub fn child_agents(&self) -> Vec<Id> {
        self.children.borrow().clone()
    }

    pub fn add_child(&self, id: Id) {
        let mut children = self.children.borrow_mut();
        if !children.contains(&id) {
            children.push(id);
        }
    }

    pub fn remove_child(&self, id: &[u16]) {
        self.children.borrow_mut().retain(|entry| entry != id);
    }
}

pub struct RestoreClaim {
    assignment: Assignment,
    proof: Rc<()>,
}

impl RestoreClaim {
    pub fn current(&self) -> bool {
        self.assignment.current()
            && self
                .assignment
                .session
                .restore
                .borrow()
                .as_ref()
                .is_some_and(|proof| Rc::ptr_eq(proof, &self.proof))
    }

    /// A saved history may update only the counters of the original session.
    pub fn with_usage<T>(&self, apply: impl FnOnce(&mut SessionUsage) -> Option<T>) -> Option<T> {
        if !self.current() {
            return None;
        }
        let mut usage = self.assignment.session.usage.try_borrow_mut().ok()?;
        apply(&mut usage)
    }
}
