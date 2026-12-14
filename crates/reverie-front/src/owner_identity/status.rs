//! Native status and device observations for an already admitted browser.
use super::{Person, Reader, admit, now_ms, office_identity};
use reverie_owner_sessions::{BrowserTicket, OfficeSessions};
use reverie_store::owner_account::{Policy, status};
use serde::Serialize;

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
) -> Result<Option<CurrentStatus>, ()> {
    let Some(ticket) = token.and_then(|token| sessions.browser(token, now_ms())) else {
        return Ok(None);
    };
    let scope = ticket.scope().to_owned();
    let observed = scope.clone();
    let Some(account) = reader
        .read_from(move |root| {
            office_identity::read_status(root, &observed, now_ms()).map_err(|_| ())
        })
        .await?
    else {
        return Ok(None);
    };
    Ok(
        admit(sessions, &ticket, &account.identity, true).map(|restricted| CurrentStatus {
            scope,
            account,
            restricted,
            ticket,
        }),
    )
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

impl Status {
    pub(crate) fn with_setup(mut self, allowed: bool) -> Self {
        self.setup_available = allowed && !self.configured;
        self
    }
}

pub(crate) async fn account_status(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    token: Option<&str>,
) -> Result<Status, ()> {
    if let Some(CurrentStatus {
        scope,
        account,
        restricted,
        ..
    }) = current_status(reader, sessions, token).await?
    {
        let profile = if scope == "owner" {
            reader.profile().await
        } else {
            office_identity::PrimaryProfile::default()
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
    let (configured, policy) = reader
        .read_from(|root| status::primary(root).map_err(|_| ()))
        .await?;
    Ok(Status {
        configured,
        setup_available: false,
        signed_in: false,
        policy,
        username: None,
        must_change: None,
        details: None,
        identity: None,
    })
}
