//! The self-identity endpoint reads the existing account and roster, never a second account store.
use reverie_contracts::js_json::{self, Value};
use reverie_owner_sessions::{BrowserAccess, OfficeSessions};
use reverie_store::owner_account::office_identity;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::value::RawValue;
use std::{
    io,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;

const READ_TIMEOUT: Duration = Duration::from_millis(750);

pub(super) struct Reader {
    root: Option<PathBuf>,
    slot: Arc<Semaphore>,
}

impl Reader {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            slot: Arc::new(Semaphore::new(1)),
        }
    }

    async fn read(&self, scope: String) -> Result<Option<office_identity::OfficeIdentity>, ()> {
        let root = self.root.clone().ok_or(())?;
        let permit = self.slot.clone().try_acquire_owned().map_err(|_| ())?;
        let work = tokio::task::spawn_blocking(move || {
            // A blocked filesystem read keeps its slot even if the HTTP caller times out.
            let _permit = permit;
            let root = root.canonicalize().ok()?;
            office_identity::read(&root, &scope).ok().flatten()
        });
        tokio::time::timeout(READ_TIMEOUT, work)
            .await
            .map_err(|_| ())?
            .map_err(|_| ())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frame {
    pub version: u8,
    pub identity: Query,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Query {
    token: Option<Box<RawValue>>,
    mixed_identity: bool,
    cross_site: bool,
    blocked_scopes: Vec<String>,
    primary_name: Option<Box<RawValue>>,
    primary_avatar: Option<String>,
}

#[derive(Serialize)]
struct Person {
    id: String,
    username: String,
    #[serde(serialize_with = "write_name")]
    name: Vec<u16>,
    role: &'static str,
    primary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar: Option<String>,
}

#[derive(Serialize)]
struct Data {
    person: Person,
}

#[derive(Serialize)]
struct Response {
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Data>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'static str>,
}

impl Response {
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

pub(super) async fn answer(
    reader: &Reader,
    sessions: &mut OfficeSessions,
    query: Query,
) -> io::Result<String> {
    let reply = identify(reader, sessions, query).await;
    serde_json::to_string(&reply).map_err(io::Error::other)
}

fn now_ms() -> u64 {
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

async fn identify(reader: &Reader, sessions: &mut OfficeSessions, query: Query) -> Response {
    let Some(ticket) = query
        .token
        .as_deref()
        .and_then(|token| serde_json::from_str::<String>(token.get()).ok())
        .and_then(|token| sessions.browser(&token, now_ms()))
    else {
        return Response::missing();
    };
    if query
        .blocked_scopes
        .iter()
        .any(|scope| scope == ticket.scope())
    {
        return Response::missing();
    }
    let scope = ticket.scope().to_owned();
    let identity = match reader.read(scope.clone()).await {
        Ok(Some(identity)) => identity,
        Ok(None) => return Response::missing(),
        Err(()) => return Response::refuse(503, "Office identity is unavailable"),
    };
    match sessions.admit_browser(
        ticket,
        now_ms(),
        identity.epoch,
        identity.account_id,
        identity.must_change,
    ) {
        Some(BrowserAccess::Full) => {}
        Some(BrowserAccess::Restricted) => {
            return Response::refuse(403, "Change the one-time password first");
        }
        None => return Response::missing(),
    }
    if query.mixed_identity {
        return Response::refuse(403, "Use your human login");
    }
    if query.cross_site {
        return Response::refuse(403, "Requests must come from this console");
    }
    let primary = scope == "owner";
    let (name, avatar) = if primary {
        (
            query
                .primary_name
                .as_deref()
                .and_then(profile_name)
                .unwrap_or(identity.name),
            query.primary_avatar.filter(|avatar| !avatar.is_empty()),
        )
    } else {
        (identity.name, identity.avatar)
    };
    Response {
        status: 200,
        error: None,
        data: Some(Data {
            person: Person {
                id: scope,
                username: identity.username,
                name,
                role: identity.role.name(),
                primary,
                avatar,
            },
        }),
    }
}
