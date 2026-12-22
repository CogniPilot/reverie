//! Who asks for the Board: the signed-in owner, or an agent as its employee's session.
//!
//! The shared admission decides which caller this is and whether the route is one they may
//! reach at all. The Board handlers of the console then took the caller for the owner only
//! when no agent session was named, and for an agent only by the exact session it named.
use super::{UNAVAILABLE, board_reply};
use crate::{
    office_http::{Office, Problem, Reply, admission, worker::AgentProof},
    owner_identity::CurrentStatus,
};
use hyper::HeaderMap;
use reverie_contracts::{board_issues::BoardError, board_state::Author};
use reverie_core::office_access as access;
use reverie_store::{
    StoreError,
    board::{self, Writer},
    experts,
};
use std::path::Path;

pub(super) const SEPARATE: Problem = Problem::new(
    409,
    "Use the company console for the Board in separate-workspace mode",
);

pub(super) enum Caller {
    Owner(Box<CurrentStatus>),
    Agent(Agent),
}

/// An agent session, with the evidence that it is the caller.
pub(super) struct Agent {
    session: String,
    /// A laptop's machine credential. Without one the Office runs no laptops, and the session
    /// is one the saved terminals hold.
    proof: Option<Box<AgentProof>>,
}

fn refused(status: u16, text: &str) -> Reply {
    board_reply(Err(BoardError::new(status, text))).unwrap_or_else(Problem::reply)
}

impl Office {
    /// The caller of a Board route, or the console's refusal.
    pub(super) async fn board_caller(
        &self,
        route: access::Route<'static>,
        headers: &HeaderMap,
    ) -> Result<Caller, Reply> {
        let admitted = self
            .admit_caller(route, headers, || SEPARATE.reply(), UNAVAILABLE.error)
            .await?;
        let Some(named) = admitted.parent else {
            return match admitted.browser {
                Some(browser) => Ok(Caller::Owner(browser)),
                None => Err(refused(403, "Verified owner or agent session required")),
            };
        };
        if admitted.service {
            return Err(refused(403, "Verified owner or agent session required"));
        }
        let laptop = admitted
            .agent
            .as_deref()
            .map(|proof| proof.session().to_owned());
        let session = match laptop.or(admitted.named) {
            Some(session) => Some(session),
            // The owner's browser named a session: the handlers took it for that agent.
            None => self.named_session(&named).await,
        };
        // The header must name exactly this session: no prefix stands in for it.
        match session.filter(|session| *session == named) {
            Some(session) => Ok(Caller::Agent(Agent {
                session,
                proof: admitted.agent,
            })),
            None => Err(refused(403, "Unknown caller session")),
        }
    }

    /// Run `work` for an agent in the data directory. `work` may ask at any point whether the
    /// agent's session is still live.
    pub(super) async fn agent_board<T: Send + 'static>(
        &self,
        agent: Agent,
        work: impl FnOnce(Seat<'_>) -> T + Send + 'static,
    ) -> Result<T, Reply> {
        let Agent { session, proof } = agent;
        let Some(proof) = proof else {
            let root = self.root.clone();
            return tokio::task::spawn_blocking(move || saved_work(&root, &session, work))
                .await
                .map_err(|_| UNAVAILABLE.reply())?
                .ok_or_else(|| refused(403, "Unknown caller session"));
        };
        self.workers
            .agent_work(*proof, move |root, live| {
                work(Seat {
                    root,
                    session: &session,
                    live,
                })
            })
            .await
            .map_err(|refused| admission::worker_refused(&refused, UNAVAILABLE.error))
    }
}

/// Run `work` for a session the saved terminals hold. None: they hold no such session.
fn saved_work<T>(root: &Path, session: &str, work: impl FnOnce(Seat<'_>) -> T) -> Option<T> {
    let live = || saved_session(root, session);
    live().then(|| {
        work(Seat {
            root,
            session,
            live: &live,
        })
    })
}

fn saved_session(root: &Path, session: &str) -> bool {
    let id: Vec<u16> = session.encode_utf16().collect();
    experts::saved_sessions(root).is_ok_and(|saved| saved.contains(&id))
}

/// An agent's session at work in the data directory.
pub(super) struct Seat<'a> {
    pub(super) root: &'a Path,
    session: &'a str,
    live: &'a dyn Fn() -> bool,
}

impl Seat<'_> {
    /// The agent as the company and chat records describe it now. The caller has just been
    /// seen live, or asks `live` itself before it uses the answer.
    pub(super) fn author(&self) -> Result<Author, StoreError> {
        board::agent_author(self.root, self.session, true)
    }

    pub(super) fn live(&self) -> bool {
        (self.live)()
    }
}

/// What an agent is told when its session ended while its request was served.
pub(super) fn lost() -> BoardError {
    BoardError::new(403, "Current employee session required")
}

impl Writer for Seat<'_> {
    type Credential = ();

    fn admit(&self) -> Option<()> {
        Some(())
    }

    fn live(&self, (): &()) -> bool {
        Seat::live(self)
    }

    fn author(&self, root: &Path) -> Result<Author, StoreError> {
        board::agent_author(root, self.session, true)
    }

    fn lost(&self) -> BoardError {
        lost()
    }
}
