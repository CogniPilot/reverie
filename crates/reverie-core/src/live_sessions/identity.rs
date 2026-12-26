//! One native identity follows a live session through registration, restore and cleanup.
use super::{Id, RegisteredUsage};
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

    pub fn clear_children(&self) {
        self.children.borrow_mut().clear();
    }
}
