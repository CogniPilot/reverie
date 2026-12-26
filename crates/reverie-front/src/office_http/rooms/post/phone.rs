//! The owner's phone status and the owner's lasting choice for an employee, at
//! `/api/chatrooms/phone-status` and `PUT /api/chatrooms/phone-status/:target`.
use super::{CurrentStatus, Office, Problem, Reply, Role, UNAVAILABLE, WritingAuthority};
use crate::office_http::{read_json_body, serialize_success};
use hyper::{Method, Request, body::Incoming};
use reverie_store::{
    boxed_worker, chat_audit,
    phone_modes::{self, Mode, Status},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::Path, time::Duration};
use tokio::{task::spawn_blocking, time::timeout};

const PATH: &str = "/api/chatrooms/phone-status";
const FORBIDDEN: Problem = Problem::new(
    403,
    "Verified owner or exact bound employee caller required",
);
const NOT_EMPLOYEE: Problem = Problem::new(403, "Target is not an employee in your company");
const UNCONFIRMED: Problem = Problem::new(
    503,
    "The phone status change is unconfirmed. Read it before trying again",
);

/// Whose phone status a request changes.
pub(in crate::office_http) enum Target {
    Owner,
    Session(String),
}

/// A read of the caller's status, or a change for a target.
pub(in crate::office_http) enum Phone {
    Read,
    Set(Target),
}

impl Phone {
    pub(in crate::office_http) fn at(method: &Method, path: &str) -> Option<Self> {
        let tail = path.strip_prefix(PATH)?;
        match (method, tail) {
            (&Method::GET, "") => Some(Self::Read),
            (&Method::PUT, tail) => {
                let target = tail.strip_prefix('/')?;
                if target.is_empty() || target.contains('/') {
                    return None;
                }
                Some(Self::Set(if target == "owner" {
                    Target::Owner
                } else {
                    Target::Session(target.to_owned())
                }))
            }
            _ => None,
        }
    }

    pub(in crate::office_http) fn writes(&self) -> bool {
        matches!(self, Self::Set(_))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    mode: Mode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OwnView {
    can_set_own: bool,
    can_set_agents: bool,
    #[serde(rename = "self")]
    caller: &'static str,
    alert_mode: Status,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Changed {
    alert_mode: Status,
}

impl Office {
    pub(in crate::office_http::rooms) async fn phone(
        &self,
        phone: Phone,
        browser: CurrentStatus,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Err(FORBIDDEN);
        }
        match phone {
            Phone::Read => {
                let root = self.root.clone();
                let status = spawn_blocking(move || {
                    phone_modes::owner_status(&root, super::now_ms() as f64)
                })
                .await
                .map_err(|_| UNAVAILABLE)?
                .map_err(|_| UNAVAILABLE)?;
                serialize_success(OwnView {
                    can_set_own: true,
                    can_set_agents: true,
                    caller: "owner",
                    alert_mode: status,
                })
            }
            Phone::Set(target) => {
                let body = read_json_body(request, 256).await?;
                let choice: Choice = serde_json::from_slice(&body).map_err(|_| {
                    Problem::new(400, "Expected only mode: ring, vibrate or silent")
                })?;
                self.set_phone(target, choice.mode, browser).await
            }
        }
    }

    async fn set_phone(
        &self,
        target: Target,
        mode: Mode,
        browser: CurrentStatus,
    ) -> Result<Reply, Problem> {
        let root = self.root.clone();
        let sessions = self.sessions.clone();
        let input_owner = self.input_owner.clone();
        let chat_files = self.chat_files.clone();
        let change = spawn_blocking(move || {
            let authority = WritingAuthority {
                target: "",
                browser: &browser,
                sessions: &sessions,
                input_owner: &input_owner,
                chat_files: &chat_files,
            };
            change(&root, &target, mode, || {
                let guard = sessions.blocking_lock();
                authority.browser_current(&root, &guard)
            })
        });
        let status = timeout(Duration::from_secs(4), change)
            .await
            .map_err(|_| UNCONFIRMED)?
            .map_err(|_| UNCONFIRMED)??;
        serialize_success(Changed { alert_mode: status })
    }
}

/// Audit the request, commit the choice while the caller is still current, then audit the result,
/// as the console does.
fn change(
    root: &Path,
    target: &Target,
    mode: Mode,
    current: impl Fn() -> bool,
) -> Result<Status, Problem> {
    let employee = match target {
        Target::Owner => None,
        Target::Session(session) => Some(
            boxed_worker::employee_for_session(root, session)
                .map_err(|_| UNAVAILABLE)?
                .ok_or(NOT_EMPLOYEE)?,
        ),
    };
    let target_name = match target {
        Target::Owner => "owner",
        Target::Session(session) => session,
    };
    let now = super::now_ms() as f64;
    let before = match &employee {
        Some(employee) => phone_modes::read_status(root, employee, now),
        None => phone_modes::owner_status(root, now),
    }
    .map_err(|_| UNAVAILABLE)?;
    let audit = root.join("chatrooms.json.audit.jsonl");
    let record = |action: &str, extra: (&str, serde_json::Value)| {
        let mut entry = json!({
            "at": now, "action": action, "by": "owner", "owner": "@single", "target": target_name,
        });
        if let Some(employee) = &employee {
            entry["employeeId"] = json!(employee);
        }
        entry[extra.0] = extra.1;
        entry["mode"] = json!(mode);
        entry
    };
    let request = record("phone-status-request", ("before", json!(before)));
    chat_audit::append(&audit, &request.to_string()).map_err(|_| UNAVAILABLE)?;
    if !current() {
        return Err(FORBIDDEN);
    }
    let after = match &employee {
        Some(employee) => phone_modes::set_employee_preference(root, employee, mode, now, &current),
        None => phone_modes::set_owner_lease(root, mode, now, &current),
    }
    .map_err(|_| UNCONFIRMED)?;
    let changed = record("phone-status-changed", ("after", json!(after)));
    // The choice is committed; a failed second audit line must not report a refused write.
    let _ = chat_audit::append(&audit, &changed.to_string());
    Ok(after)
}
