//! Public Office commands. The server resolves identity and visibility.
mod board;
pub mod chat;
mod employee;
mod frames;
mod hooks;
mod identity;
mod journal;
mod people;
mod plan_allocations;
mod plan_logins;
mod plan_moves;
mod plan_profiles;
mod sign_in;
mod terminal;
use clap::{Parser, Subcommand};
pub use hooks::{
    BOXED_CALLBACK_BYTES, CHAT_WAKE_WINDOW_SECONDS, COMPACT_FINISHED, ChatWake, chat_context,
    chat_wake, compaction_callback, provider_callback, status_callback,
};
use http::Uri;
pub use identity::selected_worker_identity;
pub use journal::brief::{PATH as JOURNAL_BRIEF_PATH, protocol as journal_brief_protocol};
pub use reverie_contracts::office_hook::{
    BoxedClaudeSettings, ChatContextEvent, MANAGED_CLAUDE_BRIEF, boxed_claude_settings,
};

/// Run a Board card client over the existing scoped agent transport.
pub fn board_write_protocol() -> ExitCode {
    board::write::run_protocol()
}
use reverie_contracts::js_json;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{
    env,
    ffi::OsString,
    fmt::Write as _,
    io::{self, IsTerminal, Read, Write},
    path::Path,
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "reverie",
    about = "Inspect your Office without opening a browser",
    after_help = "Start here\n  reverie login                        Sign in once as a human\n  reverie whoami                       Check the authenticated session\n  reverie channels list --json         Find channel names and IDs\n  reverie chat read 'Office' --unread  Read the next employee history page\n  reverie employees list               Check directory access\n  reverie inbox                        Read human unread counts after login\n  reverie office plans                 Inspect visible provider quotas\n\nAuthentication\n  Set REVERIE_API_URL to HTTPS or loopback HTTP. A laptop uses its installed\n  identity. Humans run reverie login once. It asks for the username and password,\n  then keeps the session in a private file for later commands on this computer.\n  reverie logout ends that session. A reverie_owner token piped with\n  --session-stdin still works and takes precedence. Never put credentials on the\n  command line. Exact reads only acknowledge with --acknowledge.\n\nAutomation\n  Most commands emit a versioned JSON result. Plans keeps its existing account\n  list and account object formats. See reverie office plans --help."
)]
struct Args {
    /// Emit JSON. Terminal watch emits one JSON object per event.
    #[arg(long, global = true)]
    json: bool,
    /// Read a human Office session from a pipe instead of the one saved by login.
    /// Never pass the secret as an argument.
    #[arg(long, global = true)]
    session_stdin: bool,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Sign in as a human and keep the session for later commands.
    #[command(
        after_help = "Run reverie login in a terminal. It asks for your username and password and\nnever shows the password. It asks for an authenticator or recovery code when the\naccount uses two-step sign-in, and for a new password when the account still has\na one-time password.\n\nWithout a terminal, pipe the username, the password and any code on separate\nlines. The session is saved for the server in REVERIE_API_URL under\nXDG_STATE_HOME, by default ~/.local/state/reverie/office-sessions, readable\nonly by you. An employee session never uses it. reverie logout ends it."
    )]
    Login,
    /// End the session saved by login and delete it from this computer.
    Logout,
    /// Show the authenticated human or current laptop session.
    Whoami,
    /// Look up the intended state of employees visible to this identity.
    #[command(
        subcommand,
        after_help = "Use an exact name or full employee ID. Quote names with spaces.\nExample  reverie employees show 'Casey Lee' --json\nA directory entry does not establish terminal readiness."
    )]
    Employees(employee::Action),
    /// Inspect the human roster and its eligible channels using an owner session.
    #[command(
        subcommand,
        after_help = "Example  reverie office people list --session-stdin --json\nSign in with reverie login or pipe your owner session to stdin. An employee token cannot list human accounts."
    )]
    People(people::Action),
    /// Read your memory brief or inspect a journal as owner.
    #[command(
        subcommand,
        after_help = "Examples\n  reverie office journal brief --json\n  reverie office journal show expert-casey --session-stdin --json\nThe brief uses your installed laptop identity. Journal show requires the employee's full ID and an owner session."
    )]
    Journal(journal::Action),
    /// Read the Board and file or update cards through the Office API.
    #[command(subcommand)]
    Board(board::Action),
    /// List terminals, inspect recovery, read scrollback, or follow live output.
    #[command(
        subcommand,
        after_help = "Examples\n  reverie office terminal list --session-stdin\n  reverie office terminal status SESSION_ID --session-stdin\n  reverie office terminal reconcile SESSION_ID --observation running --session-stdin\n  reverie office terminal show SESSION_ID --lines 80 --session-stdin\n  reverie office terminal watch SESSION_ID --session-stdin\n\nSign in with reverie login or pipe your owner session to stdin. Use the session ID from list."
    )]
    Terminal(terminal::Action),
    /// Discover channels visible to this identity.
    Channels {
        #[command(subcommand)]
        command: Channels,
    },
    /// Read a conversation using your authenticated Office identity.
    #[command(subcommand)]
    Chat(Chat),
    /// List channels with unread messages or mentions for this human, without marking them read.
    Inbox,
    /// Read usage and resets for the subscription plans your Office identity can see.
    #[command(
        after_help = "Examples\n  reverie office plans --json\n  reverie office plans show 'Codex Gmail'\n  reverie office plans moves --session-stdin\n\nPlan quota reads can use your installed laptop identity or a human session.\nMove status requires an owner session. In JSON mode, lists return arrays and\nsingle-record reads return objects. An unsuccessful read exits 1."
    )]
    Plans {
        #[command(subcommand)]
        command: Option<Plans>,
    },
}

#[derive(Subcommand)]
enum Plans {
    /// Read one visible plan by its exact label or ID, ignoring case.
    Show { name: String },
    /// Show which sessions and employees are assigned to each plan as owner.
    #[command(
        after_help = "Sign in with reverie login, or pipe your owner session to\nreverie office plans allocations --session-stdin."
    )]
    Allocations,
    /// List, register or rename subscription account profiles as owner.
    #[command(
        after_help = "Examples\n  reverie office plans profiles --session-stdin\n  reverie office plans profiles add 'Team Codex' --provider openai --session-stdin\n\nSign in with reverie login or pipe an owner session to stdin. Registration\nreturns the new profile ID."
    )]
    Profiles {
        #[command(subcommand)]
        command: Option<plan_profiles::Action>,
    },
    /// Start, inspect, complete or cancel sign-in to a subscription account.
    #[command(
        subcommand,
        after_help = "Examples\n  reverie office plans login start ACCOUNT_ID --session-stdin\n  reverie office plans login status LOGIN_ID --session-stdin\n  reverie office plans login cancel LOGIN_ID --session-stdin\n\nGet the account ID from plans profiles. Open the URL printed by login status.\nFor Claude, pipe your owner session and returned code on separate lines to\nlogin code LOGIN_ID --session-stdin. After reverie login, pipe only the code to\nlogin code LOGIN_ID. For Codex, enter the device code on the\nprovider page and check login status again."
    )]
    Login(plan_logins::Action),
    /// Preview, inspect or abandon plan moves as owner.
    #[command(
        after_help = "Examples\n  reverie office plans moves --session-stdin\n  reverie office plans moves preview --employee EMPLOYEE_ID --session SESSION_ID --session-stdin\n  reverie office plans moves status MOVE_ID --session-stdin --json\n  reverie office plans moves abandon MOVE_ID --employee EMPLOYEE_ID --session-stdin\n\nSign in with reverie login or pipe your owner session token to stdin. Find\nemployee and session IDs with\nreverie office employees show NAME --json. Find move IDs in the recent moves list."
    )]
    Moves {
        #[command(subcommand)]
        command: Option<plan_moves::Action>,
    },
}

fn plans_path(action: &Option<Plans>) -> Result<String> {
    if matches!(action, Some(Plans::Allocations)) {
        return Ok(reverie_contracts::subscription_profiles_v1::ALLOCATIONS_PATH.into());
    }
    let mut path = String::from("/api/v1/plans?view=terminal");
    if let Some(Plans::Show { name }) = action {
        if name.encode_utf16().count() > 200 {
            return Err((
                "invalid_plan_name",
                "Plan labels and IDs are limited to 200 characters",
            ));
        }
        path.push_str("&name=");
        encode_component(&mut path, name);
    }
    Ok(path)
}

fn encode_component(path: &mut String, value: &str) {
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            path.push(char::from(byte));
        } else {
            let _ = write!(path, "%{byte:02X}");
        }
    }
}

fn plans_report(action: &Option<Plans>, data: &Value) -> Result<(Value, String)> {
    let result = &data["result"];
    let valid = match action {
        None => result.is_array(),
        Some(Plans::Show { .. }) => result.is_object(),
        Some(
            Plans::Moves { .. } | Plans::Profiles { .. } | Plans::Login(_) | Plans::Allocations,
        ) => false,
    };
    let text = data["text"].as_str().filter(|_| valid).ok_or(INVALID)?;
    Ok((result.clone(), text.to_owned()))
}

#[derive(Subcommand)]
enum Channels {
    /// List current channels without any message bodies.
    List,
}

#[derive(Subcommand)]
enum Chat {
    /// Inspect queued and held chat deliveries for the current employee.
    #[command(
        after_help = "Use your installed laptop identity. The report is read-only.\nUse reverie chat read --room ROOM --message ID to inspect a held message."
    )]
    DeliveryStatus,
    /// Handle an exact employee notice, set it aside, or record its replacement.
    #[command(
        after_help = "Examples\n  reverie chat handle MESSAGE_ID --room 'Office'\n  reverie chat handle MESSAGE_ID --room 'Office' --stale\n  reverie chat handle MESSAGE_ID --room 'Office' --superseded-by REPLACEMENT_ID\n  reverie chat handle --room 'Office' --before 2026-12-01T00:00:00Z --dry-run\n\nUse your installed laptop identity. This records your disposition. Use chat\nread --acknowledge for delivery confirmation and the Board for task updates."
    )]
    Handle(chat::notice::HandleOptions),
    /// Inspect one page of your owner notices or notices set aside as stale.
    #[command(
        after_help = "Examples\n  reverie chat pending --room 'Office'\n  reverie chat pending --room 'Office' --stale --json\n  reverie chat pending --room 'Office' --before-at EPOCH_MS --before-id MESSAGE_ID\n\nUse your installed laptop identity. This command only reads notice history."
    )]
    Pending(chat::notice::HistoryOptions),
    /// Send a message in a channel or direct conversation through your Office identity.
    Say(chat::Say),
    /// Open or reuse a direct conversation with a session.
    OpenDirect {
        /// Session ID from `reverie terminal list --session-stdin`.
        session: String,
    },
    /// Hide existing direct messages from your own view.
    ClearHistory {
        /// Direct conversation name or ID.
        room: String,
    },
    /// Read the current pins in a channel. Reading pins leaves unread positions and delivery receipts untouched.
    #[command(
        after_help = "Examples\n  reverie chat pins --room rules\n  reverie chat pins 'Office' --json --session-stdin"
    )]
    Pins(chat::PinOptions),
    /// Read recent messages, your next unread page, or one exact message by ID.
    #[command(
        after_help = "Examples\n  reverie chat read 'Office' --unread\n  reverie chat read --room 'Office' --message ID --part 2\n  reverie chat read 'Office' --session-stdin --shared-office --json\n\nShared Office reads require a human session and include recent channel history.\nUnread and exact reads require a laptop identity. A history page can advance\nthe employee's room cursor. Use --acknowledge only to confirm an exact read."
    )]
    Read(chat::Options),
}

#[derive(Deserialize, Serialize)]
struct Person {
    id: String,
    name: Box<RawValue>,
    role: String,
    username: String,
}

fn human_profile(raw: &str) -> Result<(String, String)> {
    #[derive(Deserialize)]
    struct Reply {
        success: bool,
        data: Identity,
    }
    #[derive(Deserialize)]
    struct Identity {
        person: Person,
    }
    let Reply {
        success: true,
        data: Identity { person },
    } = serde_json::from_str(raw).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let js_json::Value::String(name) = js_json::parse(person.name.get(), 1).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let label = format!(
        "{:?} ({:?}) · {:?}",
        String::from_utf16_lossy(&name),
        person.username,
        person.role
    );
    Ok((serde_json::to_string(&person).map_err(|_| INVALID)?, label))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Room {
    id: String,
    name: String,
    #[serde(skip_serializing)]
    archived_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unread: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mentions: Option<u64>,
}

#[derive(Deserialize)]
struct Rooms {
    #[serde(rename = "self")]
    session: Option<String>,
    rooms: Vec<Room>,
}

type Failure = (&'static str, &'static str);
type Result<T> = std::result::Result<T, Failure>;
const INVALID: Failure = ("invalid_response", "Unexpected Office response");
const AUTH: Failure = (
    "authentication_required",
    "Run reverie login, use an installed laptop identity, or pipe your current human session with --session-stdin",
);
const HUMAN: Failure = (
    "human_required",
    "Sign in with reverie login or pipe your human session with --session-stdin",
);

/// The fixed worker installation inputs. The server still checks the bound identity and scope.
#[derive(Clone, Copy)]
pub enum Origin<'a> {
    Host,
    /// The host with the human session cookie that `login` saved. The entry
    /// selects it when no session is piped, so callers pass `Host`.
    HostSession(&'a str),
    Worker {
        api_url: &'a str,
        session_id: Option<&'a str>,
        identity_file: Option<&'a Path>,
    },
}

impl Origin<'_> {
    fn on_host(self) -> bool {
        matches!(self, Self::Host | Self::HostSession(_))
    }
}

/// One authenticated request issued by a supported Office command.
pub struct OfficeRequest<'a> {
    pub method: RequestMethod,
    pub url: &'a str,
    pub headers: &'a [(&'static str, String)],
    pub body: Option<&'a str>,
}

impl OfficeRequest<'_> {
    pub fn extended_timeout_seconds(&self) -> Option<u64> {
        use reverie_contracts::terminal_api::{
            INPUT_SUFFIX, WAIT_HARD_MAX_MS, WAIT_MIN_MS, WAIT_OUTPUT_SUFFIX, WAIT_SIGNAL_SUFFIX,
            WAIT_SUBMIT_GRACE_SECONDS,
        };
        let uri = self.url.parse::<http::Uri>().ok()?;
        if let Some(seconds) = plan_logins::server_timeout(self.method, uri.path()) {
            return Some(seconds + 5);
        }
        if self.method == RequestMethod::Post
            && reverie_contracts::plan_move_status::abandon_id(uri.path()).is_some()
        {
            return Some(reverie_contracts::plan_move_status::ABANDON_RESPONSE_SECONDS + 5);
        }
        if self.method == RequestMethod::Post
            && uri.path() == reverie_contracts::plan_move_status::PREVIEW
        {
            return Some(reverie_contracts::plan_move_status::PREVIEW_RESPONSE_SECONDS + 5);
        }
        if self.method == RequestMethod::Post
            && uri.path() == reverie_contracts::board_state::import::PATH
        {
            return Some(60);
        }
        if self.method == RequestMethod::Post && session_route(uri.path(), &[INPUT_SUFFIX]) {
            let millis = self
                .body
                .and_then(input_wait_timeout)?
                .clamp(u64::from(WAIT_MIN_MS), u64::from(WAIT_HARD_MAX_MS));
            return Some(millis.div_ceil(1000) + WAIT_SUBMIT_GRACE_SECONDS + 20);
        }
        let wait = self.method == RequestMethod::Get
            && session_route(uri.path(), &[WAIT_OUTPUT_SUFFIX, WAIT_SIGNAL_SUFFIX]);
        wait.then(|| {
            let millis = uri
                .query()
                .into_iter()
                .flat_map(|query| query.split('&'))
                .find_map(|pair| {
                    pair.strip_prefix("timeout=")
                        .and_then(|value| value.parse::<u32>().ok())
                })
                .unwrap_or(WAIT_HARD_MAX_MS)
                .clamp(WAIT_MIN_MS, WAIT_HARD_MAX_MS);
            u64::from(millis).div_ceil(1000) + 30
        })
    }
}

fn session_route(path: &str, suffixes: &[&str]) -> bool {
    use reverie_contracts::terminal_api::SESSION_PREFIX;

    path.strip_prefix(SESSION_PREFIX)
        .and_then(|path| suffixes.iter().find_map(|suffix| path.strip_suffix(suffix)))
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

fn input_wait_timeout(body: &str) -> Option<u64> {
    let payload: serde_json::Value = serde_json::from_str(body).ok()?;
    let waits = payload["wait"].as_array()?;
    (!waits.is_empty()).then(|| {
        payload["waitTimeout"]
            .as_u64()
            .unwrap_or(u64::from(reverie_contracts::terminal_api::WAIT_HARD_MAX_MS))
    })
}

/// A sign-in reply. The Office returns a session only as a response cookie.
pub struct SessionReply {
    pub body: String,
    /// Every `Set-Cookie` value of the final response, unparsed.
    pub cookies: Vec<String>,
}

/// Send one sign-in request and return its body with the cookies it set.
pub type SessionRequest = fn(OfficeRequest<'_>) -> std::result::Result<SessionReply, ReadError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestMethod {
    Get,
    Post,
    Patch,
    Put,
    Delete,
}

impl RequestMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

pub enum ReadError {
    Status(u16),
    Api(u16, String),
    Unavailable,
}

/// Feed the decoded body of an authenticated Office event stream to its client.
/// The consumer returns false when it has finished.
pub type WatchRequest =
    fn(OfficeRequest<'_>, &mut dyn FnMut(&[u8]) -> bool) -> std::result::Result<(), ReadError>;

impl ReadError {
    pub fn from_response(status: u16, body: &str) -> Self {
        if body.len() <= 8192
            && let Ok(value) = serde_json::from_str::<Value>(body)
            && let Some(message) = value["error"].as_str()
        {
            let message: String = message
                .chars()
                .filter(|c| !c.is_control())
                .take(500)
                .collect();
            if !message.is_empty() {
                return Self::Api(status, message);
            }
        }
        Self::Status(status)
    }

    fn without_message(self) -> Self {
        match self {
            Self::Api(status, _) => Self::Status(status),
            error => error,
        }
    }
}

struct Credentials {
    session: Option<String>,
    headers: Vec<(&'static str, String)>,
}

fn human_cookie(mut input: impl Read) -> Result<String> {
    let mut raw = String::new();
    input
        .by_ref()
        .take(128)
        .read_to_string(&mut raw)
        .map_err(|_| AUTH)?;
    let raw = raw.strip_suffix('\n').unwrap_or(&raw);
    let token = raw.strip_prefix("reverie_owner=").unwrap_or(raw);
    if token.len() != 43
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(AUTH);
    }
    Ok(format!("reverie_owner={token}"))
}

fn worker_credentials(id: &str, token: String) -> Result<Credentials> {
    if id.is_empty()
        || id.len() > 100
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(AUTH);
    }
    Ok(Credentials {
        session: Some(id.to_owned()),
        headers: vec![
            ("X-Reverie-Parent-Session", id.to_owned()),
            ("X-Reverie-Worker-Identity", token),
        ],
    })
}

fn credentials(human: bool, origin: Origin<'_>) -> Result<Credentials> {
    if let Origin::Worker {
        session_id,
        identity_file,
        ..
    } = origin
    {
        if human {
            return Err(AUTH);
        }
        let session_id = session_id
            .filter(|id| {
                uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.hyphenated().to_string() == *id)
            })
            .ok_or(AUTH)?;
        let token = identity_file.and_then(identity::read).ok_or(AUTH)?;
        return worker_credentials(session_id, token);
    }
    if human {
        let cookie = match origin {
            Origin::HostSession(saved) => saved.to_owned(),
            _ if io::stdin().is_terminal() || sign_in::laptop_selected() => return Err(AUTH),
            _ => human_cookie(io::stdin().lock())?,
        };
        return Ok(Credentials {
            session: None,
            headers: vec![("Cookie", cookie)],
        });
    }
    let id = env::var("REVERIE_SESSION_ID").map_err(|_| AUTH)?;
    let token = selected_worker_identity().ok().flatten().ok_or(AUTH)?;
    worker_credentials(&id, token)
}

fn base_url(url: &str, worker: bool) -> Result<&str> {
    let invalid = if worker {
        ("invalid_server", "Use the installed Office address")
    } else {
        (
            "invalid_server",
            "Set REVERIE_API_URL to HTTPS or loopback HTTP",
        )
    };
    let base = url.trim_end_matches('/');
    let uri: Uri = base.parse().map_err(|_| invalid)?;
    let authority = uri.authority().ok_or(invalid)?;
    if uri.query().is_some()
        || base.contains('\\')
        || base.contains('#')
        || authority.host().is_empty()
        || authority.as_str().contains('@')
    {
        return Err(invalid);
    }
    let local = matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match (worker, uri.scheme_str()) {
        (true, Some("http" | "https"))
            if base.len() <= 2048
                && (authority.as_str() == authority.host()
                    || authority.port_u16().is_some_and(|port| port != 0)) => {}
        (false, Some("https")) => {}
        (false, Some("http")) if local => {}
        _ => return Err(invalid),
    }
    Ok(base)
}

fn connection(human: bool, origin: Origin<'_>) -> Result<(String, Credentials)> {
    let configured;
    let base = match &origin {
        Origin::Host | Origin::HostSession(_) => {
            configured = env::var("REVERIE_API_URL").unwrap_or_default();
            base_url(&configured, false)?
        }
        Origin::Worker { api_url, .. } => base_url(api_url, true)?,
    };
    Ok((base.to_owned(), credentials(human, origin)?))
}

fn request_origin(base: &str) -> Result<String> {
    let uri: http::Uri = base.parse().map_err(|_| INVALID)?;
    let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else {
        return Err(INVALID);
    };
    Ok(format!("{scheme}://{authority}"))
}

fn chat_command(
    mut options: chat::Options,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    mut request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> ExitCode {
    options.json = json;
    if options.shared_office && !human {
        return chat_failure(json, "human_session", HUMAN.1, 3);
    }
    if human && (options.unread || options.message.is_some()) {
        return chat_failure(
            json,
            "human_session",
            "Unread and exact reads require a laptop identity",
            3,
        );
    }
    let (mut flow, mut event) = chat::ReadFlow::start(options);
    let (base, credentials) = match connection(human, origin) {
        Ok(connection) => connection,
        Err((code, message)) => return chat_failure(json, code, message, 3),
    };
    let mut view = None;
    let mut stdout = io::stdout().lock();
    loop {
        event = match event {
            chat::Event::Request(step) => match request(OfficeRequest {
                method: if step.body.is_some() {
                    RequestMethod::Post
                } else {
                    RequestMethod::Get
                },
                url: &format!("{base}{}", step.suffix()),
                headers: &credentials.headers,
                body: step.body.as_deref(),
            }) {
                Ok(raw) => flow.received(200, &raw),
                Err(ReadError::Status(status) | ReadError::Api(status, _)) => {
                    flow.received(status, "")
                }
                Err(ReadError::Unavailable) => flow.received(0, ""),
            },
            chat::Event::Display(page) => {
                if json {
                    view = Some(page);
                } else if writeln!(stdout, "{}", chat::render(&page))
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    return ExitCode::from(4);
                }
                flow.displayed()
            }
            chat::Event::Done {
                error,
                acknowledged,
            } => {
                if let Some(error) = error {
                    drop(stdout);
                    return chat_failure(json, "chat_read_failed", &error, 4);
                }
                if let Some(view) = view
                    && writeln!(stdout, "{}", chat::output_json(view, acknowledged)).is_err()
                {
                    return ExitCode::from(4);
                }
                return ExitCode::SUCCESS;
            }
        };
    }
}

fn chat_failure(as_json: bool, code: &str, message: &str, status: u8) -> ExitCode {
    if as_json {
        let error = json!({"version":1,"success":false,"error":{"code":code,"message":message}});
        let _ = writeln!(io::stdout().lock(), "{error}");
    } else {
        eprintln!("reverie: {message}");
    }
    ExitCode::from(status)
}

fn run(
    args: &Args,
    human: bool,
    origin: Origin<'_>,
    mut request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> Result<(String, String)> {
    if let Action::Plans {
        command: Some(command),
    } = &args.command
    {
        match command {
            Plans::Moves { command } => {
                return plan_moves::run(command.as_ref(), human, origin, request);
            }
            Plans::Profiles { command } => {
                return plan_profiles::run(command.as_ref(), human, origin, request);
            }
            Plans::Login(action) => {
                return plan_logins::run(action, human, origin, request);
            }
            Plans::Show { .. } | Plans::Allocations => (),
        }
    }
    if matches!(
        args.command,
        Action::People(_)
            | Action::Journal(_)
            | Action::Board(board::Action::Waiting)
            | Action::Plans {
                command: Some(Plans::Allocations)
            }
    ) && !human
    {
        return Err(HUMAN);
    }
    let (base, Credentials { session, headers }) = connection(human, origin)?;
    if let Action::Board(board::Action::Card(card)) = &args.command
        && !matches!(card, board::Card::Show { .. })
    {
        return board::write::run(card, &base, headers, session.is_some(), request);
    }
    let path = office_read_path(&args.command, session.is_some(), args.json)?;
    // Never redirect a session credential or substitute another identity.
    let outcome = request(OfficeRequest {
        method: RequestMethod::Get,
        url: &format!("{base}{path}"),
        headers: &headers,
        body: None,
    })
    .map_err(ReadError::without_message);
    if matches!(origin, Origin::HostSession(_)) && matches!(outcome, Err(ReadError::Status(401))) {
        return Err(sign_in::EXPIRED);
    }
    read_report(args, session.as_deref(), outcome)
}

fn read_report(
    args: &Args,
    session: Option<&str>,
    outcome: std::result::Result<String, ReadError>,
) -> Result<(String, String)> {
    let value = match outcome {
        Ok(text) if matches!(args.command, Action::Whoami) && session.is_none() => {
            return human_profile(&text);
        }
        Ok(text) if matches!(args.command, Action::People(_)) => return people::report(&text),
        Ok(text)
            if matches!(
                args.command,
                Action::Plans {
                    command: Some(Plans::Allocations)
                }
            ) =>
        {
            return plan_allocations::report(&text);
        }
        Ok(text) if matches!(args.command, Action::Journal(_)) => return journal::report(&text),
        Ok(text) if let Action::Board(command) = &args.command => {
            return board::report(command, args.json, &text);
        }
        Ok(text) => {
            let value: Value = serde_json::from_str(&text).map_err(|_| INVALID)?;
            if value["success"] != true {
                return Err(INVALID);
            }
            value
        }
        Err(ReadError::Status(401 | 403)) => {
            return Err(("refused", "Office refused this identity or action"));
        }
        Err(ReadError::Status(404)) if matches!(args.command, Action::Plans { .. }) => {
            return Err((
                "plan_missing",
                "No matching plan is visible to this session",
            ));
        }
        Err(ReadError::Status(404)) if matches!(args.command, Action::Journal(_)) => {
            return Err((
                "employee_missing",
                "No matching employee is visible to this owner",
            ));
        }
        Err(ReadError::Status(400)) if matches!(args.command, Action::Board(_)) => {
            return Err((
                "invalid_board_query",
                "The Board refused the filters or caller scope",
            ));
        }
        Err(ReadError::Status(404)) if matches!(args.command, Action::Board(_)) => {
            return Err((
                "board_issue_missing",
                "The Board card or endpoint is unavailable",
            ));
        }
        Err(ReadError::Status(409)) if matches!(args.command, Action::Plans { .. }) => {
            return Err((
                "plan_ambiguous",
                "More than one visible plan has that label. Use the ID from reverie office plans --json",
            ));
        }
        _ => {
            return Err((
                "unavailable",
                "Office read failed. Check the server URL and connection",
            ));
        }
    };
    project(&args.command, session, &value["data"]).map(|(data, text)| (data.to_string(), text))
}

fn office_read_path(action: &Action, worker: bool, json: bool) -> Result<String> {
    let path = match (action, worker) {
        (Action::Plans { command }, _) => return plans_path(command),
        (Action::Journal(command), _) => return journal::path(command),
        (Action::Board(command), _) => return board::path(command, json),
        (Action::Employees(_), _) => "/api/company",
        (Action::People(people::Action::List), _) => "/api/office/accounts",
        (Action::Whoami, false) => "/api/office/me",
        (Action::Chat(Chat::DeliveryStatus), true) => reverie_contracts::chat_delivery_status::PATH,
        (Action::Chat(Chat::DeliveryStatus), false) => {
            return Err((
                "employee_required",
                "Delivery status requires a laptop identity",
            ));
        }
        (Action::Inbox, true) => {
            return Err((
                "human_required",
                "Use reverie agent chat summary for employee attention",
            ));
        }
        (_, true) => "/api/v1/chatrooms?member=self",
        (_, false) => "/api/v1/chatrooms",
    };
    Ok(path.into())
}

fn project(action: &Action, session: Option<&str>, data: &Value) -> Result<(Value, String)> {
    if let Action::Plans { command } = action {
        return plans_report(command, data);
    }
    if let Action::Employees(command) = action {
        return employee::report(command, data);
    }
    if let Action::Chat(Chat::DeliveryStatus) = action {
        return chat::delivery_report(data);
    }
    let listing = Rooms::deserialize(data).map_err(|_| INVALID)?;
    if listing.session.as_deref() != session {
        return Err(INVALID);
    }
    if let (Action::Whoami, Some(id)) = (action, session) {
        return Ok((json!({"sessionId":id}), format!("Employee session {id:?}")));
    }
    let mut visible = Vec::new();
    let mut lines = Vec::new();
    for mut room in listing
        .rooms
        .into_iter()
        .filter(|r| r.archived_at.is_none())
    {
        let suffix = if session.is_some() {
            // The channel API's counters belong to humans.
            room.unread = None;
            room.mentions = None;
            String::new()
        } else {
            let unread = room.unread.ok_or(INVALID)?;
            let mentions = room.mentions.ok_or(INVALID)?;
            if matches!(action, Action::Inbox) && unread == 0 && mentions == 0 {
                continue;
            }
            format!(" · {unread} unread · {mentions} mentions")
        };
        lines.push(format!("{:?} ({:?}){suffix}", room.name, room.id));
        visible.push(room);
    }
    if lines.is_empty() {
        lines.push(
            if matches!(action, Action::Inbox) {
                "No unread channels."
            } else {
                "No current channels."
            }
            .into(),
        );
    }
    Ok((json!({"rooms":visible}), lines.join("\n")))
}

/// Parse an Office command and return the chosen output and exit status.
pub fn entry(
    raw: impl Iterator<Item = OsString>,
    origin: Origin<'_>,
    request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
    watch: Option<WatchRequest>,
    session: Option<SessionRequest>,
) -> ExitCode {
    let argv: Vec<_> = std::iter::once(OsString::from("reverie"))
        .chain(raw)
        .collect();
    let args = match Args::try_parse_from(&argv) {
        Ok(args) => args,
        Err(error) if error.use_stderr() && argv.iter().any(|arg| arg == "--json") => {
            let message = json!({"version":1,"success":false,"error":{"code":"usage","message":"Run reverie office --help for supported commands and arguments."}});
            let _ = writeln!(io::stdout().lock(), "{message}");
            return ExitCode::from(2);
        }
        Err(error) => error.exit(),
    };
    if let Some(action) = sign_in::Command::of(&args.command) {
        let options = sign_in::Options {
            json: args.json,
            piped: args.session_stdin,
        };
        return sign_in::command(action, options, origin, session);
    }
    // A piped session wins. Otherwise a human on the host uses the saved one.
    let saved = match sign_in::saved(args.session_stdin, origin) {
        Ok(saved) => saved,
        Err((code, message)) => return chat_failure(args.json, code, message, 3),
    };
    let human = args.session_stdin || saved.is_some();
    let origin = saved.as_deref().map_or(origin, Origin::HostSession);
    dispatch(args, human, origin, request, watch)
}

fn dispatch(
    args: Args,
    human: bool,
    origin: Origin<'_>,
    request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
    watch: Option<WatchRequest>,
) -> ExitCode {
    if let Action::Chat(Chat::Read(options)) = args.command {
        return chat_command(options, args.json, human, origin, request);
    }
    if let Action::Chat(Chat::Pins(options)) = args.command {
        return chat_command(options.read(human), args.json, human, origin, request);
    }
    if let Action::Chat(Chat::Handle(options)) = args.command {
        return chat::notice::handle(options, args.json, human, origin, request);
    }
    if let Action::Chat(Chat::Pending(options)) = args.command {
        return chat::notice::pending(options, args.json, human, origin, request);
    }
    if let Action::Chat(Chat::Say(options)) = args.command {
        return chat::say(options, args.json, human, origin, request);
    }
    if let Action::Chat(Chat::OpenDirect { session }) = args.command {
        return chat::open_direct(&session, args.json, human, origin, request);
    }
    if let Action::Chat(Chat::ClearHistory { room }) = args.command {
        return chat::clear_history(&room, args.json, human, origin, request);
    }
    if let Action::Journal(journal::Action::Brief { hook_event }) = args.command {
        return journal::brief::command(args.json, hook_event, human, origin, request);
    }
    if let Action::Terminal(action) = args.command {
        return terminal::entry(action, args.json, human, origin, request, watch);
    }
    if let Action::Board(board::Action::Track(action)) = &args.command {
        return board::write::entry(args.json, human, origin, |base, headers, worker| {
            board::track::run(action, base, headers, worker, request)
        });
    }
    if let Action::Board(board::Action::Decision(action)) = &args.command {
        return board::write::entry(args.json, human, origin, |base, headers, worker| {
            board::decision::run(action, base, headers, worker, request)
        });
    }
    if let Action::Board(board::Action::Entries(action)) = &args.command {
        return board::write::entry(args.json, human, origin, |base, headers, worker| {
            board::entries::run(action, base, headers, worker, request)
        });
    }
    if let Action::Board(board::Action::Notes(action)) = &args.command {
        return board::write::entry(args.json, human, origin, |base, headers, worker| {
            board::notes::run(action, base, headers, worker, request)
        });
    }
    if let Action::Board(action) = &args.command
        && let Some(files) = board::import::files(action)
    {
        return board::write::entry(args.json, human, origin, |base, headers, worker| {
            board::import::run(&files, base, headers, worker, request)
        });
    }
    let raw_result = matches!(args.command, Action::Plans { .. } | Action::Board(_));
    report(run(&args, human, origin, request), args.json, raw_result)
}

fn report(result: Result<(String, String)>, json: bool, raw_result: bool) -> ExitCode {
    let (text, code) = match result {
        Ok((data, text)) => (
            match (json, raw_result) {
                (false, _) => text,
                (true, true) => data,
                (true, false) => format!(r#"{{"data":{data},"success":true,"version":1}}"#),
            },
            0,
        ),
        Err((code, message)) => {
            let status = if raw_result {
                1
            } else if matches!(
                code,
                "refused"
                    | "authentication_required"
                    | "session_expired"
                    | "human_required"
                    | "employee_missing"
                    | "employee_ambiguous"
            ) {
                3
            } else {
                4
            };
            if !json {
                eprintln!("reverie: {message}");
                return ExitCode::from(status);
            }
            let error = if raw_result {
                json!({"success":false,"error":message})
            } else {
                json!({"version":1,"success":false,"error":{"code":code,"message":message}})
            };
            (error.to_string(), status)
        }
    };
    if writeln!(io::stdout().lock(), "{text}").is_err() {
        return ExitCode::from(4);
    }
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_identity_json_preserves_javascript_display_names_and_projects_public_fields() {
        let (json, display) = human_profile(r#"{"success":true,"data":{"person":{"id":"owner","name":"\ud800\nOwner","username":"owner","role":"owner","primary":true}}}"#).unwrap();
        assert!(json.contains(r#""name":"\ud800\nOwner""#));
        assert!(!json.contains("primary"));
        assert!(!display.contains('\n'));
        assert!(human_profile(r#"{"success":true,"data":{"person":{"id":"owner","name":42,"username":"owner","role":"owner"}}}"#).is_err());
    }

    #[test]
    fn strict_session_input_and_transport() {
        let key = "g".repeat(43);
        let cookie = format!("reverie_owner={key}");
        for value in [key.clone(), format!("{cookie}\n")] {
            assert_eq!(human_cookie(value.as_bytes()).unwrap(), cookie);
        }
        for value in ["x", &format!("{key}\nX: header"), &format!("{key};a=b")] {
            assert!(human_cookie(value.as_bytes()).is_err());
        }
        for url in [
            "http://office.example",
            "https://owner@office.example",
            "http://localhost.example",
            "https://office.example/?t=1",
        ] {
            assert!(base_url(url, false).is_err());
        }
        assert!(base_url("http://127.0.0.1:3000", false).is_ok());
        assert!(base_url("https://office.example/company", false).is_ok());
        assert!(base_url("http://reverie:3000/company", true).is_ok());
        assert!(base_url("http://user@reverie:3000", true).is_err());
        assert!(base_url("http://reverie:99999", true).is_err());
        assert!(base_url("http://reverie:0", true).is_err());
        assert!(base_url("https://reverie:3000", true).is_ok());
        assert!(base_url("https://reverie:0", true).is_err());
    }

    #[test]
    fn inbox_projects_only_unread_active_rooms_and_escapes_control_characters() {
        let data = json!({"rooms":[
            {"id":"r","name":"a\n\u{1b}[31m","unread":0,"mentions":1,"lastMessage":"private"},
            {"id":"s","name":"quiet","unread":0,"mentions":0},
            {"id":"t","name":"old","unread":1,"mentions":1,"archivedAt":123}
        ]});
        let (out, text) = project(&Action::Inbox, None, &data).unwrap();
        assert_eq!(out["rooms"].as_array().unwrap().len(), 1);
        assert!(out["rooms"][0].get("lastMessage").is_none());
        assert!(!text.contains(['\n', '\u{1b}']));
        assert!(!text.contains("private"));
    }

    #[test]
    fn session_must_match_and_never_inherits_owner_counts() {
        let data =
            json!({"self":"agent","rooms":[{"id":"r","name":"chat","unread":10,"mentions":1}]});
        let list = Action::Channels {
            command: Channels::List,
        };
        assert!(project(&list, None, &data).is_err());
        assert!(project(&list, Some("other"), &data).is_err());
        let (out, _) = project(&list, Some("agent"), &data).unwrap();
        assert_eq!(out["rooms"][0], json!({"id":"r","name":"chat"}));
    }
}
