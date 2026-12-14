//! The owner endpoint over the existing employee journal and company membership.
use super::{BrowserHeaders, Office, Reply, json_reply, serialize_success};
use crate::{
    owner_identity::{self, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use hyper::{Method, Uri};
use reverie_store::{
    employee_journal::{Journal, ReadRequest},
    owner_account::office_identity::{Role, primary_employee_exists},
};
use serde_json::{json, value::RawValue};
use tokio::time::timeout;

const MAX_ENTRY: u64 = 9_007_199_254_740_991;

pub(super) struct Route<'a> {
    employee: &'a str,
    query: Option<&'a str>,
}

impl<'a> Route<'a> {
    pub(super) fn at(method: &Method, uri: &'a Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        let employee = uri
            .path()
            .strip_prefix("/api/company/employees/")?
            .strip_suffix("/journal")?;
        (!employee.contains('/')).then_some(Self {
            employee,
            query: uri.query(),
        })
    }
}

#[derive(Clone, Copy)]
struct Refusal {
    status: u16,
    code: &'static str,
    message: &'static str,
}

impl Refusal {
    const UNAVAILABLE: Self = Self {
        status: 503,
        code: "JOURNAL_UNAVAILABLE",
        message: "journal unavailable",
    };
    const OWNER: Self = Self {
        status: 403,
        code: "JOURNAL_UNAVAILABLE",
        message: "owner only",
    };
    const SIGN_IN: Self = Self {
        status: 401,
        code: "JOURNAL_UNAVAILABLE",
        message: "Sign in first",
    };
    const MISSING: Self = Self {
        status: 404,
        code: "JOURNAL_NOT_FOUND",
        message: "no such employee",
    };
    const INVALID: Self = Self {
        status: 400,
        code: "JOURNAL_INVALID",
        message: "invalid journal request",
    };

    fn reply(self) -> Reply {
        json_reply(
            self.status,
            &json!({ "success": false, "error": self.message, "errorCode": self.code }),
        )
    }
}

impl Office {
    pub(super) async fn employee_journal(
        &self,
        route: Route<'_>,
        proof: BrowserHeaders<'_>,
    ) -> Reply {
        self.owner_journal(route, proof)
            .await
            .unwrap_or_else(Refusal::reply)
    }

    async fn owner_journal(
        &self,
        route: Route<'_>,
        proof: BrowserHeaders<'_>,
    ) -> Result<Reply, Refusal> {
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, proof.token, &[])
                .await
                .map_err(|error| {
                    if error.http().0 == 401 {
                        Refusal::SIGN_IN
                    } else {
                        Refusal::UNAVAILABLE
                    }
                })?;
        if browser.scope != "owner"
            || browser.restricted
            || browser.account.identity.role != Role::Owner
        {
            return Err(Refusal::OWNER);
        }
        if matches!(
            std::env::var("REVERIE_MULTIUSER").as_deref(),
            Ok("1" | "true")
        ) {
            return Err(Refusal {
                status: 409,
                code: "JOURNAL_UNAVAILABLE",
                message: "Use the company console for journals in separate-workspace mode",
            });
        }
        let query = before(route.query)?;
        let employee = super::headers::path_component(route.employee, 1200)
            .filter(|id| (1..=100).contains(&id.encode_utf16().count()) && !id.contains('/'))
            .ok_or(Refusal::MISSING)?;
        let page = self
            .reader
            .read_from(move |root| {
                if !primary_employee_exists(root, &employee).map_err(|_| ())? {
                    return Ok(None);
                }
                let journal = Journal::open(&root.join("employee-journal.db")).map_err(|_| ())?;
                let request = ReadRequest::primary_owner_page(
                    employee,
                    query,
                    now_ms().try_into().unwrap_or(i64::MAX),
                );
                let page = journal.read(request, |_, _| Ok(None)).map_err(|_| ())?;
                Ok(Some(page))
            })
            .await
            .map_err(|_| Refusal::UNAVAILABLE)?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| Refusal::UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, now_ms()) {
            return Err(Refusal::SIGN_IN);
        }
        drop(sessions);
        let data = RawValue::from_string(page.ok_or(Refusal::MISSING)?)
            .map_err(|_| Refusal::UNAVAILABLE)?;
        serialize_success(data).map_err(|_| Refusal::UNAVAILABLE)
    }
}

fn before(query: Option<&str>) -> Result<Option<u64>, Refusal> {
    let Some(query) = query.filter(|query| !query.is_empty()) else {
        return Ok(None);
    };
    let digits = query.strip_prefix("before=").ok_or(Refusal::INVALID)?;
    let cursor = digits
        .parse::<u64>()
        .ok()
        .filter(|value| (1..=MAX_ENTRY).contains(value))
        .ok_or(Refusal::INVALID)?;
    Ok(Some(cursor))
}
