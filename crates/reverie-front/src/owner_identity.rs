//! The installed front resolves browser credentials against the existing account and roster.
use crate::owner_streams::OwnerStreams;
use reverie_contracts::js_json::{self, Value};
use reverie_core::office_access::{self, Route};
use reverie_owner_sessions::{BrowserAccess, BrowserTicket, OfficeSessions};
use reverie_store::owner_account::Policy;
use reverie_store::owner_account::office_identity::{self, PrimaryProfile};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::value::RawValue;
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;

const READ_TIMEOUT: Duration = Duration::from_millis(750);

mod setup;
mod status;
pub(crate) use setup::Gate;
pub(crate) use status::{
    CurrentStatus, ReadRefusal, account_status, current_status, devices, mutation_status,
};

pub(super) struct Reader {
    root: Option<PathBuf>,
    slot: Arc<Semaphore>,
    setup: Gate,
    pristine_policy: Policy,
}

impl Reader {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self::for_installation(root, Gate::from_environment())
    }

    pub(super) fn for_installation(root: Option<PathBuf>, setup: Gate) -> Self {
        let policy = if setup.enabled() {
            Policy::Enforce
        } else {
            Policy::Off
        };
        Self::with_setup(root, setup, policy)
    }

    pub(super) fn with_setup(root: Option<PathBuf>, setup: Gate, pristine_policy: Policy) -> Self {
        Self {
            root,
            slot: Arc::new(Semaphore::new(1)),
            setup,
            pristine_policy,
        }
    }

    pub(super) async fn initialize_setup(&self) {
        if self.setup.enabled() && self.root.is_some() {
            let gate = self.setup.clone();
            if self
                .read_from(move |root| Ok(gate.available(root)))
                .await
                .is_err()
            {
                self.setup.close();
            }
        }
    }

    pub(super) fn close_setup(&self) {
        self.setup.close();
    }

    pub(super) async fn read(
        &self,
        scope: String,
    ) -> Result<Option<office_identity::OfficeIdentity>, ()> {
        self.read_from(move |root| Ok(office_identity::read(root, &scope).ok().flatten()))
            .await
    }

    async fn profile(&self) -> PrimaryProfile {
        self.read_from(|root| office_identity::primary_profile(root).map_err(|_| ()))
            .await
            .unwrap_or_default()
    }

    pub(crate) async fn read_from<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Path) -> Result<T, ()> + Send + 'static,
    ) -> Result<T, ()> {
        let root = self.root.clone().ok_or(())?;
        let permit = self.slot.clone().try_acquire_owned().map_err(|_| ())?;
        let work = tokio::task::spawn_blocking(move || {
            // A blocked filesystem read keeps its slot even if the HTTP caller times out.
            let _permit = permit;
            let root = root.canonicalize().map_err(|_| ())?;
            read(&root)
        });
        tokio::time::timeout(READ_TIMEOUT, work)
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frame {
    version: u8,
    identity: Option<IdentityQuery>,
    browser: Option<BrowserQuery>,
    #[serde(rename = "accountRead")]
    account_read: Option<status::Query>,
    logout: Option<BrowserLogout>,
    track: Option<StreamQuery>,
    release: Option<ReleaseQuery>,
    #[serde(rename = "accessChange")]
    access_change: Option<AccessChange>,
}

pub(super) const SESSION_UNAVAILABLE: &str = r#"{"outcome":"unavailable"}"#;

impl Frame {
    pub(super) fn unavailable(&self) -> &'static str {
        if self.identity.is_some() || self.account_read.is_some() {
            r#"{"status":503,"error":"Office authentication is unavailable"}"#
        } else {
            SESSION_UNAVAILABLE
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StreamQuery {
    token: Box<RawValue>,
    connection: String,
    blocked_scopes: Vec<String>,
    response: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseQuery {
    connection: String,
    lease: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessChange {
    scope: String,
    active: bool,
}

impl AccessChange {
    fn apply(self, sessions: &mut OfficeSessions) -> &'static str {
        let applied = if self.active {
            sessions.begin_access_change(self.scope)
        } else {
            sessions.end_access_change(&self.scope)
        };
        if applied {
            r#"{"outcome":"applied"}"#
        } else {
            r#"{"outcome":"refused"}"#
        }
    }
}

impl ReleaseQuery {
    fn apply(self, streams: Option<&OwnerStreams>) -> StreamReceipt {
        let Some(streams) = streams else {
            return StreamReceipt::Unavailable;
        };
        let (Ok(connection), Ok(lease)) = (self.connection.parse(), self.lease.parse()) else {
            return StreamReceipt::Refused;
        };
        streams.release(connection, lease);
        StreamReceipt::Released
    }
}

#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
enum StreamReceipt {
    Tracked { lease: String },
    Released,
    Refused,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct BrowserLogout {
    token: Box<RawValue>,
    same_origin: bool,
}

#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
enum LogoutReceipt {
    CrossOrigin,
    Revoked { scopes: Vec<String> },
}

impl BrowserLogout {
    fn apply(self, sessions: &mut OfficeSessions) -> LogoutReceipt {
        if !self.same_origin {
            return LogoutReceipt::CrossOrigin;
        }
        let scopes = browser_token(&self.token)
            .map_or_else(Vec::new, |token| sessions.revoke_browser(&token));
        LogoutReceipt::Revoked { scopes }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct IdentityQuery {
    token: Option<Box<RawValue>>,
    mixed_identity: bool,
    cross_site: bool,
    blocked_scopes: Vec<String>,
    primary_name: Option<Box<RawValue>>,
    primary_avatar: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct BrowserQuery {
    token: Option<Box<RawValue>>,
    blocked_scopes: Vec<String>,
    touch: bool,
    view: BrowserView,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum BrowserView {
    Session,
    Identity(Profile),
    Admission(LimitedQuery),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    name: Option<Box<RawValue>>,
    avatar: Option<String>,
}

impl Profile {
    fn parsed(self) -> PrimaryProfile {
        PrimaryProfile {
            name: self.name.as_deref().and_then(profile_name),
            avatar: self.avatar.filter(|avatar| !avatar.is_empty()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct LimitedQuery {
    route: MatchedRoute,
    mixed_identity: bool,
    same_origin: bool,
    upgrade: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MatchedRoute {
    method: String,
    matched: Option<String>,
    path: Option<String>,
    accepts_html: bool,
}

impl LimitedQuery {
    fn admit(&self, restricted: bool) -> &'static str {
        let route = Route {
            method: &self.route.method,
            matched: self.route.matched.as_deref(),
            path: self.route.path.as_deref(),
            accepts_html: self.route.accepts_html,
        };
        office_access::limited(
            route,
            restricted,
            self.mixed_identity,
            self.same_origin,
            self.upgrade,
        )
        .name()
    }
}

#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
enum BrowserReceipt {
    Absent,
    Unavailable,
    Current {
        id: String,
        role: &'static str,
        restricted: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        person: Option<Person>,
        #[serde(skip_serializing_if = "Option::is_none")]
        limited: Option<&'static str>,
    },
}

struct LiveBrowser {
    ticket: BrowserTicket,
    identity: office_identity::OfficeIdentity,
    restricted: bool,
}

impl LiveBrowser {
    fn project(self, profile: PrimaryProfile) -> Person {
        Person::project(self.ticket.scope(), self.identity, profile)
    }

    fn receipt(self, view: BrowserView) -> BrowserReceipt {
        let id = self.ticket.scope().to_owned();
        let role = self.identity.role.name();
        let restricted = self.restricted;
        let (person, limited) = match view {
            BrowserView::Identity(profile) => (Some(self.project(profile.parsed())), None),
            BrowserView::Admission(query)
                if self.identity.role == office_identity::Role::Limited =>
            {
                (None, Some(query.admit(restricted)))
            }
            _ => (None, None),
        };
        BrowserReceipt::Current {
            id,
            role,
            restricted,
            person,
            limited,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Person {
    id: String,
    username: String,
    #[serde(serialize_with = "write_name")]
    name: Vec<u16>,
    role: &'static str,
    primary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar: Option<String>,
}

impl Person {
    pub(super) fn project(
        scope: &str,
        identity: office_identity::OfficeIdentity,
        profile: PrimaryProfile,
    ) -> Self {
        let primary = scope == "owner";
        let (name, avatar) = if primary {
            (profile.name.unwrap_or(identity.name), profile.avatar)
        } else {
            (identity.name, identity.avatar)
        };
        Self {
            id: scope.to_owned(),
            username: identity.username,
            name,
            role: identity.role.name(),
            primary,
            avatar,
        }
    }
}
#[derive(Serialize)]
struct Data {
    person: Person,
}

#[derive(Serialize)]
pub(super) struct Response {
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Data>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'static str>,
}

impl Response {
    pub(super) fn into_http(self) -> serde_json::Result<(u16, String)> {
        #[derive(Serialize)]
        struct ApiResponse {
            success: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            data: Option<Data>,
            #[serde(skip_serializing_if = "Option::is_none")]
            error: Option<&'static str>,
        }
        let body = ApiResponse {
            success: self.data.is_some(),
            data: self.data,
            error: self.error,
        };
        Ok((self.status, serde_json::to_string(&body)?))
    }

    fn refuse(status: u16, error: &'static str) -> Self {
        Self {
            status,
            error: Some(error),
            data: None,
        }
    }

    fn missing() -> Self {
        Self::refuse(401, "Sign in first")
    }
}

pub(super) async fn identify_http(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    token: Option<&str>,
) -> Response {
    let browser = match observe(reader, sessions, token, &[], true).await {
        Ok(Some(browser)) => browser,
        Ok(None) => return Response::missing(),
        Err(()) => return Response::refuse(503, "Office identity is unavailable"),
    };
    if browser.restricted {
        return Response::refuse(403, "Change the one-time password first");
    }
    let profile = if browser.ticket.scope() == "owner" {
        reader.profile().await
    } else {
        PrimaryProfile::default()
    };
    identified(browser, profile)
}

pub(super) async fn answer(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    streams: Option<&OwnerStreams>,
    frame: Frame,
) -> io::Result<String> {
    match (
        frame.version,
        frame.identity,
        frame.browser,
        frame.account_read,
        frame.logout,
        frame.track,
        frame.release,
        frame.access_change,
    ) {
        (1, Some(query), None, None, None, None, None, None) => {
            serde_json::to_string(&identify(reader, sessions, query).await)
                .map_err(io::Error::other)
        }
        (1, None, Some(query), None, None, None, None, None) => {
            serde_json::to_string(&browser(reader, sessions, query).await).map_err(io::Error::other)
        }
        (1, None, None, Some(query), None, None, None, None) => {
            query.answer(reader, sessions).await
        }
        (1, None, None, None, Some(logout), None, None, None) => {
            serde_json::to_string(&logout.apply(sessions)).map_err(io::Error::other)
        }
        (1, None, None, None, None, Some(query), None, None) => {
            serde_json::to_string(&track(reader, sessions, streams, query).await)
                .map_err(io::Error::other)
        }
        (1, None, None, None, None, None, Some(query), None) => {
            serde_json::to_string(&query.apply(streams)).map_err(io::Error::other)
        }
        (1, None, None, None, None, None, None, Some(change)) => {
            Ok(change.apply(sessions).to_owned())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Office browser frame",
        )),
    }
}

async fn track(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    streams: Option<&OwnerStreams>,
    query: StreamQuery,
) -> StreamReceipt {
    let Some(streams) = streams else {
        return StreamReceipt::Unavailable;
    };
    let Ok(id) = query.connection.parse::<u64>() else {
        return StreamReceipt::Refused;
    };
    match observe(
        reader,
        sessions,
        browser_token(&query.token).as_deref(),
        &query.blocked_scopes,
        false,
    )
    .await
    {
        Ok(Some(browser))
            if !browser.restricted && browser.identity.role == office_identity::Role::Owner =>
        {
            if let Some(lease) = streams.bind(id, browser.ticket, query.response) {
                StreamReceipt::Tracked {
                    lease: lease.to_string(),
                }
            } else {
                StreamReceipt::Refused
            }
        }
        Ok(_) => StreamReceipt::Refused,
        Err(()) => StreamReceipt::Unavailable,
    }
}

pub(crate) fn browser_token(raw: &RawValue) -> Option<String> {
    serde_json::from_str(raw.get()).ok()
}

async fn browser(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    query: BrowserQuery,
) -> BrowserReceipt {
    match observe(
        reader,
        sessions,
        query.token.as_deref().and_then(browser_token).as_deref(),
        &query.blocked_scopes,
        query.touch,
    )
    .await
    {
        Ok(Some(browser)) => browser.receipt(query.view),
        Ok(None) => BrowserReceipt::Absent,
        Err(()) => BrowserReceipt::Unavailable,
    }
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}

fn write_name<S: Serializer>(name: &[u16], serializer: S) -> Result<S::Ok, S::Error> {
    let mut text = String::new();
    js_json::quote(&mut text, name);
    RawValue::from_string(text)
        .map_err(serde::ser::Error::custom)?
        .serialize(serializer)
}

fn profile_name(raw: &RawValue) -> Option<Vec<u16>> {
    let Value::String(units) = js_json::parse(raw.get(), 1).ok()? else {
        return None;
    };
    (!units.is_empty()).then_some(units)
}

async fn observe(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    token: Option<&str>,
    blocked_scopes: &[String],
    touch: bool,
) -> Result<Option<LiveBrowser>, ()> {
    let Some(ticket) = observed_ticket(sessions, token, blocked_scopes) else {
        return Ok(None);
    };
    let scope = ticket.scope().to_owned();
    let Some(identity) = reader.read(scope.clone()).await? else {
        return Ok(None);
    };
    let access = admit(sessions, &ticket, &identity, touch);
    Ok(access.map(|restricted| LiveBrowser {
        ticket,
        identity,
        restricted,
    }))
}

fn observed_ticket(
    sessions: &mut OfficeSessions,
    token: Option<&str>,
    blocked_scopes: &[String],
) -> Option<BrowserTicket> {
    token
        .and_then(|token| sessions.browser(token, now_ms()))
        .filter(|ticket| !blocked_scopes.iter().any(|scope| scope == ticket.scope()))
}

fn admit(
    sessions: &mut OfficeSessions,
    ticket: &BrowserTicket,
    identity: &office_identity::OfficeIdentity,
    touch: bool,
) -> Option<bool> {
    sessions
        .admit_browser(
            ticket,
            now_ms(),
            identity.epoch,
            identity.account_id,
            identity.must_change,
            touch,
        )
        .map(|access| matches!(access, BrowserAccess::Restricted))
}

async fn identify(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    query: IdentityQuery,
) -> Response {
    let browser = match observe(
        reader,
        sessions,
        query.token.as_deref().and_then(browser_token).as_deref(),
        &query.blocked_scopes,
        true,
    )
    .await
    {
        Ok(Some(browser)) => browser,
        Ok(None) => return Response::missing(),
        Err(()) => return Response::refuse(503, "Office identity is unavailable"),
    };
    if browser.restricted {
        return Response::refuse(403, "Change the one-time password first");
    }
    if query.mixed_identity {
        return Response::refuse(403, "Use your human login");
    }
    if query.cross_site {
        return Response::refuse(403, "Requests must come from this console");
    }
    identified(
        browser,
        Profile {
            name: query.primary_name,
            avatar: query.primary_avatar,
        }
        .parsed(),
    )
}

fn identified(browser: LiveBrowser, profile: PrimaryProfile) -> Response {
    Response {
        status: 200,
        error: None,
        data: Some(Data {
            person: browser.project(profile),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn account_reads_refuse_ineligible_proofs_before_reading_account_data() {
        let mut sessions = OfficeSessions::default();
        let reader = Reader::new(None);
        for (view, token, mixed, cross_site, status) in [
            ("devices", None, false, false, 401),
            ("status", Some("other"), true, false, 403),
            ("status", None, false, true, 403),
            ("status", None, false, false, 503),
        ] {
            let frame = serde_json::from_str(&json!({"version":1,"accountRead":{
                "view":view,"token":token,"mixedIdentity":mixed,"crossSite":cross_site,"blockedScopes":[]
            }}).to_string()).unwrap();
            let reply = answer(&reader, &mut sessions, None, frame).await.unwrap();
            let result: serde_json::Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(result["status"], status);
            assert!(result.get("data").is_none());
        }
    }

    #[tokio::test]
    async fn browser_probe_distinguishes_account_reader_failure_from_an_absent_proof() {
        let mut sessions = OfficeSessions::default();
        let now = now_ms();
        let issued = sessions.dispatch(&json!({
            "version":1, "scope":"owner",
            "request":{"op":"issue","nowMs":now,"observedEpoch":3,
                "account":{"version":1,"username":"fixture","epoch":3,"passwordChangedAt":1,
                    "mustChange":false,"password":{"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"}}},
        }).to_string()).unwrap();
        let issued: serde_json::Value = serde_json::from_str(&issued).unwrap();
        let token = issued["token"].as_str().unwrap();
        let reader = Reader::new(None);
        for (cookie, blocked, expected) in [
            (token, vec!["owner"], "absent"),
            ("invalid", Vec::new(), "absent"),
            (token, Vec::new(), "unavailable"),
        ] {
            let frame = serde_json::from_str(&json!({
                "version":1,"browser":{"token":cookie,"view":"session","touch":false,"blockedScopes":blocked}
            }).to_string()).unwrap();
            let result = answer(&reader, &mut sessions, None, frame).await.unwrap();
            let result: serde_json::Value = serde_json::from_str(&result).unwrap();
            assert_eq!(result["outcome"], expected);
        }
    }
}
