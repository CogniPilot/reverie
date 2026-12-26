//! Standalone browser authentication and Office identity over the installed data store.
mod account;
mod account_routes;
mod admission;
mod board;
mod console_body;
mod docker_resources;
mod experts;
mod headers;
mod journal;
pub(crate) mod mutations;
mod mux;
pub(crate) mod paired;
mod people;
mod plan_allocations;
mod plan_logins;
mod plan_moves;
mod plan_quotas;
mod rooms;
mod sessions;
mod setup;
mod subscription_profiles;
mod terminal;
mod worker;

use self::{
    account::Accounts,
    headers::{BrowserHeaders, Site},
};
use crate::{owner_identity, owner_streams::OwnerStreams, supervisor::Signals, tls::TlsFiles};
use http_body_util::{BodyExt, Full, Limited, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use reverie_application::office_terminals::OfficeTerminals;
use reverie_contracts::terminal_api::{INVENTORY_PATH, STREAM_TYPE};
use reverie_owner_sessions::{MAX_AGE_SECONDS, OfficeSessions};
use reverie_store::owner_account::Policy;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{convert::Infallible, io, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream},
    sync::{Mutex, mpsc},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

const CONNECTION_LIMIT: usize = 64;
const MAX_BODY: usize = 16 * 1024;
const FRONT_TIMEOUT: Duration = Duration::from_secs(5);
type ReplyBody = UnsyncBoxBody<Bytes, Infallible>;
type Reply = Response<ReplyBody>;

fn admin_phone_wake() -> bool {
    std::env::var_os("REVERIE_ADMIN_PHONE_WAKE").is_some_and(|mode| mode == "enabled")
}

#[derive(Clone, Copy)]
struct Problem {
    status: u16,
    error: &'static str,
    retry_after: Option<u64>,
}

impl Problem {
    const UNAVAILABLE: Self = Self::new(503, "Office authentication is unavailable");
    const ORIGIN: Self = Self::new(403, "Requests must come from this console");

    const fn new(status: u16, error: &'static str) -> Self {
        Self {
            status,
            error,
            retry_after: None,
        }
    }

    fn retry(locked: bool, seconds: u64) -> Self {
        let error = if locked {
            "Too many failed attempts; try again later"
        } else {
            "Wait before trying again"
        };
        Self {
            status: 429,
            error,
            retry_after: Some(seconds),
        }
    }

    fn reply(self) -> Reply {
        let Some(seconds) = self.retry_after else {
            return json_reply(
                self.status,
                &json!({ "success": false, "error": self.error }),
            );
        };
        let mut reply = json_reply(
            self.status,
            &json!({ "success": false, "error": self.error, "retryAfter": seconds }),
        );
        reply
            .headers_mut()
            .insert(header::RETRY_AFTER, seconds.into());
        reply
    }
}

impl From<owner_identity::ReadRefusal> for Problem {
    fn from(error: owner_identity::ReadRefusal) -> Self {
        let (status, text) = error.http();
        Self::new(status, text)
    }
}

struct Office {
    site: Site,
    /// The console data directory the Office's stores live in.
    root: PathBuf,
    reader: owner_identity::Reader,
    sessions: Arc<Mutex<OfficeSessions>>,
    auth: Arc<Mutex<Accounts>>,
    live_chat: Arc<Mutex<reverie_store::chat_database::office_rooms::LiveChat>>,
    chat_files: Arc<reverie_store::chat_files::ChatFiles>,
    structured_decision_writes: bool,
    terminals: terminal::TerminalReads,
    /// The owner of terminal state. The paired front shares it with the console's terminal lane.
    office_terminals: OfficeTerminals,
    session_reads: sessions::SessionReads,
    input_owner: Arc<reverie_store::terminal_receipts::InputOwner>,
    plan_activity: reverie_core::plan_move::activity::Activity,
    plan_logins: reverie_application::plan_login::Logins,
    plan_quotas: Option<plan_quotas::Plans>,
    workers: worker::Workers,
    /// The paired front's custody of browser connections the console serves. A command that
    /// ends a session closes that browser's connections here. The standalone Office has none.
    streams: Option<OwnerStreams>,
}

/// What differs between the standalone Office and the one the paired front answers with.
struct Mode {
    reader: owner_identity::Reader,
    plan_quotas: Option<plan_quotas::Plans>,
    streams: Option<OwnerStreams>,
    office_terminals: OfficeTerminals,
}

impl Office {
    fn new(
        address: SocketAddr,
        root: PathBuf,
        tls: bool,
        setup: setup::Gate,
        input_owner: reverie_store::terminal_receipts::InputOwner,
    ) -> Self {
        let mode = Mode {
            reader: owner_identity::Reader::with_setup(
                Some(root.clone()),
                setup.clone(),
                Policy::Enforce,
            ),
            plan_quotas: plan_quotas::Plans::start(root.clone()),
            streams: None,
            office_terminals: OfficeTerminals::installed(),
        };
        Self::with(
            Site::new(address, tls),
            root,
            Arc::new(Mutex::new(OfficeSessions::default())),
            setup,
            Arc::new(input_owner),
            mode,
        )
    }

    /// The Office the paired front answers claimed routes with. It shares the front's browser
    /// sessions and terminal input lock with the console. The console still runs general
    /// scheduling and quota history while Rust resumes its own boxed recovery journals.
    fn paired(site: Site, inputs: paired::Inputs) -> Self {
        let mode = Mode {
            // The console reported an unclaimed installation's policy by whether setup is offered.
            reader: owner_identity::Reader::for_installation(
                Some(inputs.root.clone()),
                inputs.setup.clone(),
            ),
            plan_quotas: None,
            streams: Some(inputs.streams),
            office_terminals: inputs.terminals,
        };
        Self::with(
            site,
            inputs.root,
            inputs.sessions,
            inputs.setup,
            inputs.input_owner,
            mode,
        )
    }

    fn with(
        site: Site,
        root: PathBuf,
        sessions: Arc<Mutex<OfficeSessions>>,
        setup: setup::Gate,
        input_owner: Arc<reverie_store::terminal_receipts::InputOwner>,
        mode: Mode,
    ) -> Self {
        let structured_decision_writes = reverie_store::board::structured_decision_writes(&root);
        let workers = worker::Workers::new(&root, input_owner.clone());
        Self {
            site,
            root: root.clone(),
            reader: mode.reader,
            live_chat: Arc::new(Mutex::new(
                reverie_store::chat_database::office_rooms::LiveChat::new(root.clone()),
            )),
            chat_files: Arc::new(rooms::chat_files(root.clone())),
            auth: Arc::new(Mutex::new(Accounts::new(
                root.clone(),
                sessions.clone(),
                setup,
            ))),
            sessions,
            structured_decision_writes,
            terminals: terminal::TerminalReads::default(),
            office_terminals: mode.office_terminals,
            session_reads: sessions::SessionReads::default(),
            input_owner,
            plan_activity: reverie_core::plan_move::activity::Activity::default(),
            plan_logins: plan_logins::installed(root),
            plan_quotas: mode.plan_quotas,
            workers,
            streams: mode.streams,
        }
    }

    async fn route(
        self: &Arc<Self>,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        if request.uri().scheme().is_some() || request.uri().authority().is_some() {
            return Err(Problem::new(400, "Use an Office request path"));
        }
        if terminal::is_provider_hook(request.method(), request.uri()) {
            if worker::worker_headers_present(request.headers()) {
                return self.workers.hook(request, self.site.scheme()).await;
            }
            return self.provider_hook(request).await;
        }
        if let Some(route) = worker::WriteRoute::at(request.method(), request.uri()) {
            return Ok(self.workers.write(route, request, self.site.scheme()).await);
        }
        if let Some(route) = worker::ExactChatRoute::at(request.method(), request.uri()) {
            return Ok(self
                .workers
                .exact_chat(route, request, self.site.scheme())
                .await);
        }
        if let Some(target) =
            worker::ChatPostTarget::at(request.method(), request.uri(), request.headers())
        {
            return Ok(self
                .workers
                .post_chat(target, request, self.site.scheme(), self.live_chat.clone())
                .await);
        }
        if !worker::worker_headers_present(request.headers())
            && let Some(route) = rooms::Route::browser_read_alias(request.method(), request.uri())
        {
            return self.office_room(route, request, long_response).await;
        }
        if let Some(route) = worker::ChatRoute::at(request.method(), request.uri()) {
            return Ok(self
                .workers
                .chat(route, request.headers(), self.site.scheme())
                .await);
        }
        if let Some(route) = worker::Route::at(request.method(), request.uri()) {
            return Ok(self
                .workers
                .read(route, request.headers(), self.site.scheme())
                .await);
        }
        if let Some(id) = plan_moves::abandon_id(request.method(), request.uri().path()) {
            let id = id.to_owned();
            return self.abandon_plan_move(&id, request, long_response).await;
        }
        if plan_moves::is_preview(request.method(), request.uri().path()) {
            return self.preview_plan_move(request, long_response).await;
        }
        if let Some(route) =
            subscription_profiles::Route::at(request.method(), request.uri().path())
        {
            return self.office_subscription_profiles(route, request).await;
        }
        if let Some(route) = docker_resources::Route::at(request.method(), request.uri().path()) {
            return self.office_docker_resources(route, request).await;
        }
        if let Some(view) = plan_quotas::view(request.method(), request.uri()) {
            if worker::worker_headers_present(request.headers()) {
                return self.worker_plan_quotas(view, request.headers()).await;
            }
            let proof = self.site.admit(request.headers())?;
            return self.owner_plan_quotas(view, proof.token).await;
        }
        self.route_browser(request, long_response).await
    }

    /// A terminal's screen, output stream or bounded wait, when the request names one.
    async fn route_terminal_read(
        self: &Arc<Self>,
        request: &Request<Incoming>,
        token: Option<&str>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Option<Result<Reply, Problem>> {
        let (method, uri) = (request.method(), request.uri());
        if let Some(route) = terminal::Route::at(method, uri) {
            return Some(self.terminal_read(route, token).await);
        }
        if let Some(id) = terminal::stream_id(method, uri) {
            return Some(self.terminal_stream(id, token).await);
        }
        if let Some(wait) = terminal::WaitOutputRoute::at(method, uri) {
            return Some(self.terminal_wait_output(wait, token, long_response).await);
        }
        let wait = terminal::WaitSignalRoute::at(method, uri)?;
        Some(self.terminal_wait_signal(wait, token, long_response).await)
    }

    async fn route_browser(
        self: &Arc<Self>,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        // The expert routes judge agent, service and browser callers themselves.
        if let Some(route) = experts::Route::at(request.method(), request.uri().path()) {
            return self.office_experts(route, request).await;
        }
        if let Some(route) = people::Route::at(request.method(), request.uri().path()) {
            return self.people(route, request).await;
        }
        if let Some(route) = rooms::Route::at(request.method(), request.uri()) {
            return self.office_room(route, request, long_response).await;
        }
        // Plan sign-ins judge every caller themselves and admit only the owner as the owner.
        if let Some(route) = plan_logins::Route::at(request.method(), request.uri().path()) {
            return self.office_plan_login(route, request, long_response).await;
        }
        // The Board judges agent and browser callers itself, as the expert routes do.
        if let Some(route) = board::Route::at(request.method(), request.uri()) {
            return self.office_board(route, request.headers()).await;
        }
        if let Some(route) = board::WriteRoute::at(request.method(), request.uri()) {
            return self.write_board(route, request).await;
        }
        let proof = self.site.admit(request.headers())?;
        if plan_allocations::is_read(request.method(), request.uri().path()) {
            return self.plan_allocations(proof.token).await;
        }
        if let Some(route) = journal::Route::at(request.method(), request.uri()) {
            return Ok(self.employee_journal(route, proof).await);
        }
        if let Some(route) = plan_moves::Route::at(request.method(), request.uri().path()) {
            return self.plan_move_status(route, proof).await;
        }
        let observed = self.route_terminal_read(&request, proof.token, long_response);
        if let Some(reply) = observed.await {
            return reply;
        }
        if let Some(command) = terminal::TerminalCommand::at(request.method(), request.uri()) {
            let same_origin = proof.same_origin;
            let token = proof
                .token
                .map(|token| zeroize::Zeroizing::new(token.to_owned()));
            return self
                .terminal_command(
                    command,
                    same_origin,
                    token.as_deref().map(String::as_str),
                    request,
                    long_response,
                )
                .await;
        }
        match (request.method(), request.uri().path()) {
            (&Method::GET, sessions::PATH) => return self.list_sessions(proof.token).await,
            (&Method::GET, INVENTORY_PATH) => return self.mux_inventory(proof.token).await,
            (&Method::GET, reverie_contracts::terminal_api::METADATA_STATUS_PATH) => {
                return self.mux_metadata_status(proof.token).await;
            }
            _ => {}
        }
        let route = account_routes::Route::at(request.method(), request.uri().path())
            .ok_or(Problem::new(404, "Office route is unavailable"))?;
        let caller = account_routes::Caller::admitted(&proof, self.site.cookies(request.headers()));
        self.account(route, caller, request).await
    }

    async fn device_access(
        &self,
        token: Option<&str>,
    ) -> Result<owner_identity::CurrentStatus, Problem> {
        let current = self.current_browser(token).await?;
        if current.restricted {
            return Err(Problem::new(403, "Change the one-time password first"));
        }
        Ok(current)
    }

    /// Whether these headers come from the primary owner's browser, signed in, unrestricted and
    /// admitted by this site. The paired front answers nothing for anyone else.
    /// A write is claimed only with a same-origin browser `Origin`: the console also accepts a
    /// write that sends none, which Rust refuses, so such a write stays with the console.
    async fn primary_owner(&self, method: &Method, headers: &hyper::HeaderMap) -> bool {
        use reverie_store::owner_account::office_identity::Role;
        let Ok(proof) = self.site.admit(headers) else {
            return false;
        };
        let read = matches!(*method, Method::GET | Method::HEAD);
        if proof.token.is_none() || !(read || proof.same_origin) {
            return false;
        }
        self.current_browser(proof.token)
            .await
            .is_ok_and(|browser| {
                browser.scope == "owner"
                    && !browser.restricted
                    && browser.account.identity.role == Role::Owner
            })
    }

    async fn current_browser(
        &self,
        token: Option<&str>,
    ) -> Result<owner_identity::CurrentStatus, Problem> {
        let mut sessions = self.sessions.lock().await;
        owner_identity::current_status(&self.reader, &mut sessions, token, &[])
            .await
            .map_err(|_| Problem::UNAVAILABLE)?
            .ok_or(Problem::new(401, "Sign in first"))
    }

    /// Run one account command. In the paired front, a command that ended browser sessions
    /// also closes the connections those browsers still hold open through the console.
    async fn run_account<T: Send + 'static>(
        &self,
        run: impl FnOnce(&mut Accounts) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let Some(streams) = self.streams.clone() else {
            return run_account(&self.auth, run).await;
        };
        let sessions = self.sessions.clone();
        run_account(&self.auth, move |auth| {
            let previous = sessions.blocking_lock().revocations();
            let result = run(auth);
            streams.close_revoked(&sessions.blocking_lock(), previous);
            result
        })
        .await
    }

    /// Close the paired connections of browsers whose sessions ended since `previous`.
    fn end_revoked(&self, sessions: &OfficeSessions, previous: u64) {
        if let Some(streams) = &self.streams {
            streams.close_revoked(sessions, previous);
        }
    }
}

fn valid_device_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !id.contains('/')
}

async fn run_account<T: Send + 'static>(
    auth: &Arc<Mutex<Accounts>>,
    run: impl FnOnce(&mut Accounts) -> Result<T, Problem> + Send + 'static,
) -> Result<T, Problem> {
    run_account_with_timeout(auth, Problem::UNAVAILABLE, run).await
}

async fn run_account_with_timeout<T: Send + 'static>(
    auth: &Arc<Mutex<Accounts>>,
    unconfirmed: Problem,
    run: impl FnOnce(&mut Accounts) -> Result<T, Problem> + Send + 'static,
) -> Result<T, Problem> {
    let mut auth = auth
        .clone()
        .try_lock_owned()
        .map_err(|_| Problem::retry(false, 1))?;
    // The guard stays with the filesystem and scrypt work even if a client disconnects.
    let work = tokio::task::spawn_blocking(move || run(&mut auth));
    timeout(FRONT_TIMEOUT, work)
        .await
        .map_err(|_| unconfirmed)?
        .map_err(|_| unconfirmed)?
}

async fn read_json<T: DeserializeOwned>(request: Request<Incoming>) -> Result<T, Problem> {
    let body = read_json_body(request, MAX_BODY).await?;
    serde_json::from_slice(&body).map_err(|_| Problem::new(400, "Invalid Office JSON request"))
}

async fn read_json_body(request: Request<Incoming>, limit: usize) -> Result<Bytes, Problem> {
    let kind = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    if !kind
        .and_then(|kind| kind.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(Problem::new(415, "Send an application/json request"));
    }
    read_bounded_body(request, limit).await
}

async fn read_bounded_body(request: Request<Incoming>, limit: usize) -> Result<Bytes, Problem> {
    read_body_within(request, limit, FRONT_TIMEOUT).await
}

/// Read a body of at most `limit` bytes that arrives within `window`.
async fn read_body_within(
    request: Request<Incoming>,
    limit: usize,
    window: Duration,
) -> Result<Bytes, Problem> {
    let body = timeout(window, Limited::new(request.into_body(), limit).collect())
        .await
        .map_err(|_| Problem::new(408, "Office request body timed out"))?
        .map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                Problem::new(413, "Office request body is too large")
            } else {
                Problem::new(400, "Invalid Office request body")
            }
        })?;
    Ok(body.to_bytes())
}

fn with_cookie(reply: &mut Reply, cookie: String) -> Result<(), Problem> {
    let header = header::HeaderValue::from_str(&cookie).map_err(|_| Problem::UNAVAILABLE)?;
    reply.headers_mut().append(header::SET_COOKIE, header);
    Ok(())
}

fn success(data: serde_json::Value) -> Reply {
    json_reply(200, &json!({ "success": true, "data": data }))
}

fn serialize_success(data: impl Serialize) -> Result<Reply, Problem> {
    #[derive(Serialize)]
    struct ApiResponse<T> {
        success: bool,
        data: T,
    }
    let body = serde_json::to_string(&ApiResponse {
        success: true,
        data,
    })
    .map_err(|_| Problem::UNAVAILABLE)?;
    Ok(response(200, body))
}

fn json_reply(status: u16, value: &impl Serialize) -> Reply {
    response(
        status,
        serde_json::to_string(value).expect("Office response data serializes"),
    )
}

fn response(status: u16, body: impl Into<Bytes>) -> Reply {
    response_with_body(
        status,
        "application/json",
        Full::new(body.into()).boxed_unsync(),
    )
}

fn response_with_body(status: u16, content_type: &'static str, body: ReplyBody) -> Reply {
    let mut reply = Response::new(body);
    *reply.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = reply.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(content_type),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    reply
}

async fn connection<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: T,
    office: Arc<Office>,
) {
    let (extend, mut extension) = mpsc::channel(1);
    let service = service_fn(move |request| {
        let office = office.clone();
        let extend = extend.clone();
        async move {
            let reply = office
                .route(request, &extend)
                .await
                .unwrap_or_else(Problem::reply);
            if reply.headers()[header::CONTENT_TYPE] == STREAM_TYPE {
                let _ = extend.try_send(terminal::STREAM_LIFETIME);
            }
            Ok::<_, Infallible>(reply)
        }
    });
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(FRONT_TIMEOUT)
        .max_buf_size(32 * 1024)
        .max_headers(48);
    let connection = builder.serve_connection(TokioIo::new(stream), service);
    tokio::pin!(connection);
    tokio::select! {
        _ = timeout(Duration::from_secs(30), &mut connection) => {}
        Some(duration) = extension.recv() => {
            let _ = timeout(duration, connection).await;
        }
    }
}

async fn serve(stream: TcpStream, office: Arc<Office>, tls: Option<TlsAcceptor>) {
    if let Some(tls) = tls {
        if let Ok(Ok(stream)) = timeout(FRONT_TIMEOUT, tls.accept(stream)).await {
            connection(stream, office).await;
        }
    } else {
        connection(stream, office).await;
    }
}

/// Standalone mode is selected explicitly by the installing service.
pub async fn run(address: SocketAddr, root: PathBuf, tls: Option<TlsFiles>) -> io::Result<i32> {
    if !address.ip().is_loopback() || !root.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Office listener requires a loopback address and an absolute data directory",
        ));
    }
    let mut signals = Signals::start()?;
    let setup = setup::Gate::from_environment();
    let startup_setup = setup.clone();
    let (root, input_owner) = timeout(
        FRONT_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            let root = root.canonicalize()?;
            if !root.metadata()?.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Office data must be a directory",
                ));
            }
            let input_owner = reverie_store::terminal_receipts::InputOwner::acquire(&root)
                .map_err(io::Error::other)?;
            let _ = startup_setup.available(&root);
            Ok((root, input_owner))
        }),
    )
    .await
    .map_err(io::Error::other)?
    .map_err(io::Error::other)??;
    let tls = match tls {
        Some(files) => Some(TlsAcceptor::from(files.load().await?)),
        None => None,
    };
    let listener = TcpListener::bind(address).await?;
    let address = listener.local_addr()?;
    let office = Arc::new(Office::new(
        address,
        root,
        tls.is_some(),
        setup,
        input_owner,
    ));
    reverie_diagnostics::stdout(format!("{}://{address}\n", office.site.scheme()).as_bytes())?;
    let wakes = office.workers.start_wakes();
    let goals = office.workers.start_goal_reconciliation();
    let recovery = office.workers.start_boxed_recovery(false);
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = signals.received.changed() => break,
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
            stream = listener.accept(), if tasks.len() < CONNECTION_LIMIT => {
                let (stream, _) = stream?;
                tasks.spawn(serve(stream, office.clone(), tls.clone()));
            }
        }
    }
    drop(listener);
    if let Some(wakes) = &wakes {
        wakes.cancel();
    }
    if let Some(goals) = &goals {
        goals.cancel();
    }
    if let Some(recovery) = &recovery {
        recovery.cancel();
    }
    if let Some(wakes) = wakes {
        wakes.stop().await?;
    }
    if let Some(goals) = goals {
        goals.stop().await?;
    }
    if let Some(recovery) = recovery {
        recovery.stop().await?;
    }
    tasks.shutdown().await;
    let _ = timeout(FRONT_TIMEOUT, office.plan_logins.stop_all()).await;
    if let Some(plans) = &office.plan_quotas {
        let _ = timeout(FRONT_TIMEOUT, plans.settled()).await;
    }
    let _ = timeout(FRONT_TIMEOUT, office.auth.lock()).await;
    Ok(0)
}
