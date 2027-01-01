//! A live registration follows its selected terminal without keeping it alive.
use super::Revision;
use crate::session_terminal::runtime::{Runtime, RuntimeGeneration};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

/// Lightweight registrations have no terminal. Once a terminal is bound,
/// losing it must never turn the session back into a lightweight projection.
#[derive(Default)]
pub(super) enum TerminalSource {
    #[default]
    Projection,
    Terminal {
        runtime: Weak<RefCell<Runtime>>,
        provider: Weak<RefCell<Revision>>,
    },
}

impl TerminalSource {
    pub(super) fn terminal(
        runtime: &Rc<RefCell<Runtime>>,
        provider: &Rc<RefCell<Revision>>,
    ) -> Self {
        Self::Terminal {
            runtime: Rc::downgrade(runtime),
            provider: Rc::downgrade(provider),
        }
    }

    pub(super) fn claude(&self) -> Option<TerminalScope> {
        let Self::Terminal { runtime, .. } = self else {
            return None;
        };
        let runtime = runtime.upgrade()?;
        let current = runtime.try_borrow().ok()?;
        if !current.mode().iter().copied().eq("claude".encode_utf16()) {
            return None;
        }
        self.select()
    }

    pub(super) fn select(&self) -> Option<TerminalScope> {
        match self {
            Self::Projection => Some(TerminalScope::Projection),
            Self::Terminal { runtime, provider } => Some(TerminalScope::Terminal {
                runtime: runtime.upgrade()?.try_borrow().ok()?.generation(),
                provider: provider.upgrade()?.try_borrow().ok()?.clone(),
            }),
        }
    }
}

#[derive(Clone)]
pub(super) enum TerminalScope {
    Projection,
    Terminal {
        runtime: RuntimeGeneration,
        provider: Revision,
    },
}

impl TerminalScope {
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Projection, Self::Projection) => true,
            (
                Self::Terminal { runtime, provider },
                Self::Terminal {
                    runtime: next,
                    provider: after,
                },
            ) => runtime.same(next) && provider.same(after),
            _ => false,
        }
    }
}
