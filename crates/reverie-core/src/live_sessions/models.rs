//! The session edit and Quick Start share the same two independent decisions.
//! A context warning is local to the caller. A load can displace other users.
use super::{Id, SessionCaller};

mod sweep;
pub(super) use sweep::Displaced;
pub use sweep::{Displacement, ModelSweep};

// The CLI's first prompt and tool schemas alone have exceeded 36,000 tokens.
// Only adapters declaring a context length variable opt into this margin.
const SAFE_CONTEXT: u32 = 40_000;

pub struct ModelRequest {
    pub caller: SessionCaller,
    pub session: Id,
    pub endpoint: Id,
    pub model: Id,
}

pub struct RunningModel {
    pub model: Id,
    pub ready: bool,
}

#[derive(PartialEq)]
pub struct ModelUse {
    pub session: Id,
    pub owner: Option<Id>,
    pub endpoint: Id,
    pub model: Id,
}

pub enum ModelCheck {
    Warn { minimum: u32 },
    Inspect(ModelProbe),
}

pub struct ModelProbe {
    request: ModelRequest,
    swap_confirmed: bool,
}

pub enum ModelReview {
    Changed,
    Confirm {
        displaced: Id,
        // Only these observations may supply names to the caller. An empty
        // vector still requires consent if a hidden session is affected.
        visible: Vec<usize>,
    },
    Ready(Option<ModelLoad>),
}

/// The only result authorizing a speculative inference request. Consumed
/// after startup or model configuration, including when the claim is refused.
pub struct ModelLoad {
    request: ModelRequest,
    protected: Option<Id>,
}

impl ModelRequest {
    pub fn check(
        self,
        context: Option<f64>,
        confirmed: bool,
        confirmed_context: bool,
        confirmed_swap: bool,
    ) -> ModelCheck {
        if !confirmed && !confirmed_context && context.is_some_and(|n| n < f64::from(SAFE_CONTEXT))
        {
            return ModelCheck::Warn {
                minimum: SAFE_CONTEXT,
            };
        }
        ModelCheck::Inspect(ModelProbe {
            request: self,
            swap_confirmed: confirmed || confirmed_swap,
        })
    }

    fn affects(&self, peer: &ModelUse, displaced: &[u16]) -> bool {
        self.session != peer.session && self.endpoint == peer.endpoint && peer.model == displaced
    }
}

fn loaded_model(running: &[RunningModel]) -> Option<&[u16]> {
    running
        .iter()
        .find(|row| row.ready)
        .or_else(|| running.first())
        .map(|row| row.model.as_slice())
        .filter(|name| !name.is_empty())
}

impl ModelProbe {
    pub fn review(
        self,
        caller: &SessionCaller,
        running: Option<&[RunningModel]>,
        peers: &[ModelUse],
    ) -> ModelReview {
        if *caller != self.request.caller {
            return ModelReview::Changed;
        }
        let Some(running) = running else {
            return ModelReview::Ready(None);
        };
        let protected =
            loaded_model(running).filter(|id| !self.swap_confirmed && *id != self.request.model);
        if let Some(displaced) = protected {
            let mut affected = peers
                .iter()
                .enumerate()
                .filter(|(_, peer)| self.request.affects(peer, displaced))
                .peekable();
            if affected.peek().is_some() {
                let scope = caller.access();
                let visible = affected
                    .filter(|(_, peer)| scope.allows(peer.owner.as_deref()))
                    .map(|(index, _)| index)
                    .collect();
                return ModelReview::Confirm {
                    displaced: displaced.to_vec(),
                    visible,
                };
            }
        }
        if running
            .iter()
            .any(|row| row.ready && row.model == self.request.model)
        {
            return ModelReview::Ready(None);
        }
        ModelReview::Ready(Some(ModelLoad {
            request: self.request,
            protected: protected.map(<[u16]>::to_vec),
        }))
    }
}

impl ModelLoad {
    /// Never run a stale load against a replacement model or a newly busy
    /// endpoint. The effect adapter verifies the live registration again.
    pub fn claim(
        self,
        caller: &SessionCaller,
        selected: &ModelUse,
        peers: &[ModelUse],
    ) -> Option<Id> {
        let request = self.request;
        if *caller != request.caller
            || request.session != selected.session
            || selected.endpoint != request.endpoint
            || selected.model != request.model
            || !caller.access().allows(selected.owner.as_deref())
        {
            return None;
        }
        if let Some(displaced) = self.protected
            && peers.iter().any(|peer| request.affects(peer, &displaced))
        {
            return None;
        }
        Some(request.model)
    }
}

#[cfg(test)]
mod tests;
