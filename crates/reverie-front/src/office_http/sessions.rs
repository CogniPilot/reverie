//! The primary owner's list of open Office sessions, read from the saved documents and one
//! report of the Office's tmux server.
use super::{Office, Problem, Reply, response};
use crate::{
    owner_identity::{self, CurrentStatus, ReadRefusal, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use reverie_contracts::{
    js_json::{self, Object, Value},
    tmux_panes,
};
use reverie_core::terminal_pane::{PaneExits, PaneRow};
use reverie_host::tmux_observation::{office_socket_name, reconciliation_snapshot};
use reverie_store::{
    office_sessions::{Observation, SavedOfficeSessions},
    owner_account::office_identity::Role,
};
use std::{sync::Mutex, time::Duration};
use tokio::time::timeout;

pub(super) const PATH: &str = "/api/sessions";
const PANE_REPORT: Duration = Duration::from_secs(2);
const UNAVAILABLE: Problem = Problem::new(503, "Office sessions are unavailable");

/// Dead panes this Office process has seen, so each exit keeps the time it was first seen.
#[derive(Default)]
pub(super) struct SessionReads {
    exits: Mutex<PaneExits>,
}

impl Office {
    pub(super) async fn list_sessions(&self, token: Option<&str>) -> Result<Reply, Problem> {
        let browser = self.session_reader(token).await?;
        let saved = self
            .reader
            .read_from(|root| SavedOfficeSessions::read(root).map_err(|_| ()))
            .await
            .map_err(|_| UNAVAILABLE)?;
        let rows = if saved.is_empty() {
            Vec::new()
        } else {
            let panes = pane_report().await.ok_or(UNAVAILABLE)?;
            self.listed(&saved, &panes)?
        };
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, now_ms()) {
            return Err(ReadRefusal::SignIn.into());
        }
        drop(sessions);
        let mut reply = Object::default();
        reply.set("success", Value::Bool(true));
        reply.set(
            "data",
            Value::Array(rows.into_iter().map(Value::Object).collect()),
        );
        let mut body = String::new();
        js_json::stringify(&Value::Object(reply), &mut body);
        Ok(response(200, body))
    }

    /// The console serves this list to agents and services too. Here only the signed-in
    /// primary owner reads it; a limited login is refused as the console refuses it.
    async fn session_reader(&self, token: Option<&str>) -> Result<CurrentStatus, Problem> {
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, token, &[]).await?;
        if browser.restricted {
            return Err(ReadRefusal::Restricted.into());
        }
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Err(Problem::new(403, "This login has limited channel access"));
        }
        Ok(browser)
    }

    fn listed(
        &self,
        saved: &SavedOfficeSessions,
        panes: &[PaneRow],
    ) -> Result<Vec<Object>, Problem> {
        let now = now_ms() as f64;
        let mut exits = self.session_reads.exits.lock().map_err(|_| UNAVAILABLE)?;
        exits.observe(panes, now);
        Ok(saved.listing(&Observation {
            panes,
            exits: &exits,
            now,
            worker_socket: std::env::var_os("REVERIE_WORKER_SOCKET")
                .is_some_and(|socket| !socket.is_empty()),
        }))
    }
}

/// Every pane of the Office's tmux server. A server that is not running has none; a report
/// that cannot be read in full is no answer, because it cannot say which sessions are gone.
async fn pane_report() -> Option<Vec<PaneRow>> {
    let socket = office_socket_name();
    let report = timeout(PANE_REPORT, reconciliation_snapshot(&socket))
        .await
        .ok()??;
    tmux_panes::reconciliation_rows(&report)
}
