//! One native identity follows a live session through registration, restore and cleanup.
use super::{Id, RegisteredUsage, SessionUsage};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
pub struct SessionOrigin {
    pub working_dir: Option<Vec<u16>>,
    pub remote: bool,
    pub created_at: f64,
    pub worker_attach_only: bool,
    pub history_limit: f64,
    pub parent_session_id: Option<Vec<u16>>,
}

pub struct SessionIdentity {
    id: Id,
    origin: SessionOrigin,
    owner: RefCell<Rc<Option<Id>>>,
    restore: RefCell<Option<Rc<()>>>,
    parent_agent: RefCell<Option<Id>>,
    children: RefCell<Vec<Id>>,
    pub(super) usage: RegisteredUsage,
}

/// Capturing the assignment object prevents a round trip through another
/// username from restoring a former reader's or writer's authority.
#[derive(Clone)]
pub(super) struct Assignment {
    session: Rc<SessionIdentity>,
    owner: Rc<Option<Id>>,
}

impl Assignment {
    pub(super) fn clear_children(&self) {
        self.session.children.borrow_mut().clear();
    }

    pub(super) fn current(&self) -> bool {
        Rc::ptr_eq(&self.owner, &self.session.owner.borrow())
    }
}

impl SessionIdentity {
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
            owner: RefCell::new(Rc::new(owner)),
            restore: RefCell::default(),
            parent_agent: RefCell::default(),
            children: RefCell::default(),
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
        self.owner.borrow().as_ref().clone()
    }

    pub fn owned_by(&self, owner: Option<&[u16]>) -> bool {
        self.owner.borrow().as_deref() == owner
    }

    pub fn set_owner(&self, owner: Option<Id>) {
        if !self.owned_by(owner.as_deref()) {
            self.owner.replace(Rc::new(owner));
        }
    }

    pub(super) fn assignment(self: &Rc<Self>) -> Assignment {
        Assignment {
            session: Rc::clone(self),
            owner: Rc::clone(&self.owner.borrow()),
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
