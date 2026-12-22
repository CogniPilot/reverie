//! Native status and device observations for an already admitted browser.
use super::{
    Person, PrimaryProfile, Profile, Reader, admit, browser_token, now_ms, observed_ticket,
    office_identity,
};
use crate::owner_sessions::SESSION_LOCK_WAIT;
use reverie_owner_sessions::{BrowserInputScope, BrowserTicket, OfficeSessions};
use reverie_store::owner_account::{Policy, devices::DeviceView, status};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::io;
use tokio::{sync::Mutex, time::timeout};

// Fifty escaped device labels can exceed the normal request frame size.
pub(super) const MAX_READ_REPLY: usize = 64 * 1024;

pub(crate) struct CurrentStatus {
    pub(crate) scope: String,
    pub(crate) restricted: bool,
    pub(crate) account: office_identity::StatusObservation,
    pub(crate) ticket: BrowserTicket,
}

pub(crate) async fn current_status(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    token: Option<&str>,
    blocked_scopes: &[String],
) -> Result<Option<CurrentStatus>, ()> {
    let Some(ticket) = observed_ticket(sessions, token, blocked_scopes) else {
        return Ok(None);
    };
    Ok(read_status(reader, ticket.scope())
        .await?
        .and_then(|account| admit_status(sessions, ticket, account)))
}

/// Combine a new account snapshot with the credential that originally opened the journal.
pub(crate) async fn browser_input_scope(
    reader: &Reader,
    sessions: &Mutex<OfficeSessions>,
    token: Option<&str>,
) -> Result<Option<BrowserInputScope>, ()> {
    let ticket = {
        let mut sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
            .await
            .map_err(|_| ())?;
        observed_ticket(&mut sessions, token, &[])
    };
    let Some(ticket) = ticket else {
        return Ok(None);
    };
    let scope = ticket.scope().to_owned();
    let current = reader
        .read_from(move |root| office_identity::signin::current(root, scope).map_err(|_| ()))
        .await?;
    let Some(current) = current else {
        return Ok(None);
    };
    let sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
        .await
        .map_err(|_| ())?;
    sessions
        .input_scope(&ticket, now_ms(), current.session())
        .map_err(|_| ())
}

/// Mutation admission releases the shared session registry while it reads the account.
pub(crate) async fn mutation_status(
    reader: &Reader,
    sessions: &Mutex<OfficeSessions>,
    token: Option<&str>,
    blocked_scopes: &[String],
) -> Result<CurrentStatus, ReadRefusal> {
    let ticket = {
        let mut sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
            .await
            .map_err(|_| ReadRefusal::Unavailable)?;
        observed_ticket(&mut sessions, token, blocked_scopes).ok_or(ReadRefusal::SignIn)?
    };
    let account = read_status(reader, ticket.scope())
        .await
        .map_err(|()| ReadRefusal::Unavailable)?
        .ok_or(ReadRefusal::SignIn)?;
    let mut sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
        .await
        .map_err(|_| ReadRefusal::Unavailable)?;
    admit_status(&mut sessions, ticket, account).ok_or(ReadRefusal::SignIn)
}

async fn read_status(
    reader: &Reader,
    scope: &str,
) -> Result<Option<office_identity::StatusObservation>, ()> {
    let scope = scope.to_owned();
    reader
        .read_from(move |root| office_identity::read_status(root, &scope, now_ms()).map_err(|_| ()))
        .await
}

fn admit_status(
    sessions: &mut OfficeSessions,
    ticket: BrowserTicket,
    account: office_identity::StatusObservation,
) -> Option<CurrentStatus> {
    let restricted = admit(sessions, &ticket, &account.identity, true)?;
    Some(CurrentStatus {
        scope: ticket.scope().to_owned(),
        account,
        restricted,
        ticket,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    configured: bool,
    setup_available: bool,
    signed_in: bool,
    policy: Policy,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    must_change: Option<bool>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    details: Option<status::Details>,
    #[serde(skip_serializing_if = "Option::is_none")]
    identity: Option<Person>,
}

pub(crate) async fn account_status(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    token: Option<&str>,
    blocked_scopes: &[String],
    primary_profile: Option<PrimaryProfile>,
) -> Result<Status, ()> {
    if let Some(CurrentStatus {
        scope,
        account,
        restricted,
        ..
    }) = current_status(reader, sessions, token, blocked_scopes).await?
    {
        reader.setup.close();
        let profile = match primary_profile {
            Some(profile) => profile,
            None if scope == "owner" => reader.profile().await,
            None => PrimaryProfile::default(),
        };
        let username = account.identity.username.clone();
        let person = Person::project(&scope, account.identity, profile);
        return Ok(Status {
            configured: true,
            setup_available: false,
            signed_in: true,
            policy: account.policy,
            username: Some(username),
            must_change: Some(restricted),
            details: Some(account.details),
            identity: Some(person),
        });
    }
    let pristine = reader.pristine_policy;
    let public = reader
        .read_from(move |root| status::primary(root, pristine).map_err(|_| ()))
        .await?;
    Ok(Status {
        configured: public.configured,
        setup_available: reader.setup.observe(public.unclaimed),
        signed_in: false,
        policy: public.policy,
        username: None,
        must_change: None,
        details: None,
        identity: None,
    })
}

#[derive(Serialize)]
pub(crate) struct Devices {
    devices: Vec<DeviceView>,
}

#[derive(Clone, Copy)]
pub(crate) enum ReadRefusal {
    SignIn,
    Restricted,
    Unavailable,
    MixedIdentity,
    CrossSite,
}

impl ReadRefusal {
    pub(crate) fn http(self) -> (u16, &'static str) {
        match self {
            Self::SignIn => (401, "Sign in first"),
            Self::Restricted => (403, "Change the one-time password first"),
            Self::Unavailable => (503, "Office authentication is unavailable"),
            Self::MixedIdentity => (403, "Use your human login"),
            Self::CrossSite => (403, "Requests must come from this console"),
        }
    }
}

pub(crate) async fn devices(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    token: Option<&str>,
    blocked_scopes: &[String],
) -> Result<Devices, ReadRefusal> {
    let current = current_status(reader, sessions, token, blocked_scopes)
        .await
        .map_err(|()| ReadRefusal::Unavailable)?
        .ok_or(ReadRefusal::SignIn)?;
    if current.restricted {
        return Err(ReadRefusal::Restricted);
    }
    Ok(Devices {
        devices: current.account.details.devices,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum View {
    Status,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Query {
    token: Option<Box<RawValue>>,
    blocked_scopes: Vec<String>,
    primary_profile: Option<Profile>,
    mixed_identity: bool,
    cross_site: bool,
    view: View,
}

impl Query {
    pub(super) async fn answer(
        self,
        reader: &Reader,
        sessions: &mut OfficeSessions,
    ) -> io::Result<String> {
        let issue = if self.mixed_identity && self.token.is_some() {
            Some(ReadRefusal::MixedIdentity)
        } else if self.cross_site {
            Some(ReadRefusal::CrossSite)
        } else {
            None
        };
        if let Some(issue) = issue {
            return reply::<Status>(Err(issue));
        }
        let token = self.token.as_deref().and_then(browser_token);
        match self.view {
            View::Status => reply(
                account_status(
                    reader,
                    sessions,
                    token.as_deref(),
                    &self.blocked_scopes,
                    Some(
                        self.primary_profile
                            .map(Profile::parsed)
                            .unwrap_or_default(),
                    ),
                )
                .await
                .map_err(|()| ReadRefusal::Unavailable),
            ),
        }
    }
}

fn reply<T: Serialize>(result: Result<T, ReadRefusal>) -> io::Result<String> {
    #[derive(Serialize)]
    #[serde(untagged)]
    enum Receipt<T> {
        Ready { status: u16, data: T },
        Refused { status: u16, error: &'static str },
    }
    let receipt = match result {
        Ok(data) => Receipt::Ready { status: 200, data },
        Err(error) => {
            let (status, error) = error.http();
            Receipt::Refused { status, error }
        }
    };
    serde_json::to_string(&receipt).map_err(io::Error::other)
}
