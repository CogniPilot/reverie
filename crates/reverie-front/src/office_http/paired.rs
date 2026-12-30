//! The paired front answers the routes Rust owns and passes every other request to the
//! console unchanged.
//!
//! Each connection the console's main listener accepts is served as HTTP/1.1 here. A request
//! Rust claims is answered by the Office handlers. Any other request is written to a private
//! in-memory stream that the session hands to the console as this connection, and the
//! console's response is relayed back as it arrives, so event streams keep streaming. When the
//! console switches protocols, terminal WebSockets terminate here and relay messages to
//! the private console socket. Other upgrades are joined byte for byte.
//!
//! An `Owner` route is claimed only when Rust would admit the request: a host and origin the
//! console accepts, and the signed-in primary owner. Every other caller reaches the console
//! as it did before, so moving such a route never refuses a request the console would have
//! served. An `Every` route is answered here for every caller, with the console's refusals.
//! A route is matched at every address the console served it at (`aliases`).
use super::{
    Office, Problem, Reply, account_routes, headers::HostPolicy, headers::Site, owner_identity,
};
use crate::{owner_sessions::SessionRegistry, owner_streams::OwnerStreams};
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode, Uri,
    body::{Bytes, Incoming},
    client::conn::http1 as client,
    header,
    server::conn::http1 as server,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use reverie_store::terminal_receipts::InputOwner;
use std::{
    convert::Infallible,
    future::Future,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream},
    sync::{Mutex, Semaphore, mpsc},
    time::Duration,
};

/// Bytes buffered each way between the relay and the console's channel connection.
pub(crate) const RELAY_BUFFER: usize = 64 * 1024;
/// How long a client may take to send a request's headers, including an idle keep-alive.
const HEADER_TIMEOUT: Duration = Duration::from_secs(75);
/// The console's own header allowance is 16 KiB; the relay must never be the tighter bound.
const HEADER_BUFFER: usize = 64 * 1024;
/// How long ending the Office's open plan sign-ins may hold up the end of a session.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

type RelayBody = UnsyncBoxBody<Bytes, hyper::Error>;
type ConsoleSender = Arc<Mutex<client::SendRequest<RelayBody>>>;

/// Where one request is answered.
enum Answer {
    Native(Reply),
    Console(Request<Incoming>),
    TerminalSocket(
        Request<Incoming>,
        Option<reverie_application::office_terminals::OfficeTerminals>,
    ),
    TerminalStream(Request<Incoming>, terminal_stream::Stream),
    ProviderHook(Request<Incoming>),
    SessionDetail(Request<Incoming>),
    SessionSetting(
        Request<Incoming>,
        reverie_contracts::session_settings_api::Setting,
    ),
    TabLayout(Request<Incoming>),
    #[cfg(target_os = "linux")]
    TerminalWait(
        Request<Incoming>,
        reverie_application::office_terminals::OfficeTerminals,
    ),
    #[cfg(target_os = "linux")]
    TerminalResize(
        Request<Incoming>,
        reverie_application::office_terminals::OfficeTerminals,
    ),
    TerminalOutput(
        Request<Incoming>,
        reverie_application::office_terminals::OfficeTerminals,
        terminal_output::Route,
    ),
}

/// Serve one accepted connection: claimed requests here, the rest through `console`.
async fn relay<C, D, F>(client: C, console: DuplexStream, decide: D)
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    D: Fn(Request<Incoming>) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = Answer> + Send + 'static,
{
    let Ok((sender, console_connection)) = client::Builder::new()
        .max_buf_size(HEADER_BUFFER)
        .handshake::<_, RelayBody>(TokioIo::new(console))
        .await
    else {
        return;
    };
    let sender = Arc::new(Mutex::new(sender));
    let service = service_fn(move |request: Request<Incoming>| {
        let decide = decide.clone();
        let sender = sender.clone();
        async move {
            Ok::<_, Infallible>(match decide(request).await {
                Answer::Native(reply) => {
                    reply.map(|body| body.map_err(|never| match never {}).boxed_unsync())
                }
                Answer::Console(request) => {
                    let mut response = forward(&sender, request, None, false).await;
                    terminal_output::strip_internal(response.headers_mut());
                    response.headers_mut().remove(provider_hook::OUTCOME);
                    response.headers_mut().remove(session_read::OBSERVATIONS);
                    response.headers_mut().remove(session_settings::SELECTION);
                    response.headers_mut().remove(tab_layout::SELECTION);
                    #[cfg(target_os = "linux")]
                    response
                        .headers_mut()
                        .remove(terminal_wait::SELECT_TERMINAL_WAIT);
                    #[cfg(target_os = "linux")]
                    response
                        .headers_mut()
                        .remove(terminal_wait::INPUT_WAIT_HANDOFF);
                    response
                }
                Answer::TerminalSocket(request, terminals) => {
                    forward(&sender, request, terminals, true).await
                }
                Answer::TerminalStream(request, stream) => stream.serve(sender, request).await,
                Answer::ProviderHook(request) => provider_hook::serve(sender, request).await,
                Answer::SessionDetail(mut request) => {
                    session_read::prepare(request.headers_mut());
                    session_read::finish(forward(&sender, request, None, false).await).await
                }
                Answer::SessionSetting(request, setting) => {
                    session_settings::serve(sender, request, setting).await
                }
                Answer::TabLayout(request) => tab_layout::serve(sender, request).await,
                #[cfg(target_os = "linux")]
                Answer::TerminalWait(request, terminals) => {
                    terminal_wait::serve(sender, request, terminals).await
                }
                #[cfg(target_os = "linux")]
                Answer::TerminalResize(mut request, terminals) => {
                    terminal_resize::prepare(request.headers_mut());
                    terminal_resize::finish(terminals, forward(&sender, request, None, false).await)
                        .await
                }
                Answer::TerminalOutput(mut request, terminals, route) => {
                    request.headers_mut().remove(header::ACCEPT_ENCODING);
                    route.prepare_request(request.headers_mut());
                    let started = std::time::Instant::now();
                    route
                        .finish(
                            terminals,
                            forward(&sender, request, None, false).await,
                            started,
                        )
                        .await
                }
            })
        }
    });
    let mut builder = server::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .max_buf_size(HEADER_BUFFER);
    let serving = builder
        .serve_connection(TokioIo::new(client), service)
        .with_upgrades();
    // The console connection ends once the server has dropped the last request sender.
    let _ = tokio::join!(serving, console_connection.with_upgrades());
}

async fn forward(
    sender: &ConsoleSender,
    mut request: Request<Incoming>,
    terminals: Option<reverie_application::office_terminals::OfficeTerminals>,
    terminal_socket: bool,
) -> Response<RelayBody> {
    if terminal_socket {
        request
            .headers_mut()
            .remove(header::SEC_WEBSOCKET_EXTENSIONS);
        request.headers_mut().insert(
            terminal_socket::OUTPUT_FORMAT,
            header::HeaderValue::from_static("utf16le"),
        );
    }
    let upgrade = request
        .headers()
        .contains_key(header::UPGRADE)
        .then(|| hyper::upgrade::on(&mut request));
    let Some(mut response) = send(sender, request.map(BodyExt::boxed_unsync)).await else {
        return unavailable();
    };
    let Some(client_side) =
        upgrade.filter(|_| response.status() == StatusCode::SWITCHING_PROTOCOLS)
    else {
        return response.map(BodyExt::boxed_unsync);
    };
    if terminal_socket && !terminal_socket::unextended(response.headers()) {
        return unavailable();
    }
    let console_side = hyper::upgrade::on(&mut response);
    tokio::spawn(async move {
        let (Ok(client_side), Ok(console_side)) = tokio::join!(client_side, console_side) else {
            return;
        };
        let (mut client, mut console) = (TokioIo::new(client_side), TokioIo::new(console_side));
        if terminal_socket {
            terminal_socket::relay(client, console, terminals).await;
        } else {
            let _ = tokio::io::copy_bidirectional(&mut client, &mut console).await;
        }
    });
    response.map(BodyExt::boxed_unsync)
}

async fn send(sender: &ConsoleSender, request: Request<RelayBody>) -> Option<Response<Incoming>> {
    let sent = {
        let mut sender = sender.lock().await;
        sender.ready().await.ok()?;
        sender.send_request(request)
    };
    sent.await.ok()
}

fn framed_json(mut parts: hyper::http::response::Parts, body: String) -> Response<RelayBody> {
    for field in [
        header::CONTENT_LENGTH,
        header::CONTENT_ENCODING,
        header::TRANSFER_ENCODING,
        header::ETAG,
    ] {
        parts.headers.remove(field);
    }
    parts.headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    Response::from_parts(
        parts,
        Full::new(Bytes::from(body))
            .map_err(|never| match never {})
            .boxed_unsync(),
    )
}

/// The console connection is gone; this client connection closes after the reply.
fn unavailable() -> Response<RelayBody> {
    let body = Full::new(Bytes::from_static(
        br#"{"success":false,"error":"The Office console is unavailable"}"#,
    ))
    .map_err(|never| match never {})
    .boxed_unsync();
    let mut reply = Response::new(body);
    *reply.status_mut() = StatusCode::BAD_GATEWAY;
    let headers = reply.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    headers.insert(
        header::CONNECTION,
        header::HeaderValue::from_static("close"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    reply
}

/// What the paired front needs to answer claimed routes for the console's main listener.
pub(crate) struct Inputs {
    pub(crate) root: PathBuf,
    pub(crate) sessions: SessionRegistry,
    /// The connections the console serves for signed-in browsers, closed when a session ends.
    pub(crate) streams: OwnerStreams,
    pub(crate) setup: owner_identity::Gate,
    pub(crate) input_owner: Arc<InputOwner>,
    /// The owner of terminal state the console's terminal lane is served from.
    pub(crate) terminals: reverie_application::office_terminals::OfficeTerminals,
}

/// The Office the paired front answers claimed routes with.
pub(crate) struct Paired {
    office: Arc<Office>,
    recovery: Mutex<Option<super::worker::WorkerLane>>,
    mount: Mount,
    terminal_views: Arc<Semaphore>,
}

impl Paired {
    /// One Office for the main listener, bound at `address` and named `bind_host` by the console.
    pub(crate) fn start(
        inputs: Inputs,
        address: SocketAddr,
        bind_host: &str,
        tls: bool,
    ) -> Arc<Self> {
        Self::mounted(inputs, address, bind_host, tls, Mount::from_environment())
    }

    /// The same Office behind a reverse proxy that mounts it under `mount`.
    pub(crate) fn mounted(
        inputs: Inputs,
        address: SocketAddr,
        bind_host: &str,
        tls: bool,
        mount: Mount,
    ) -> Arc<Self> {
        let site = Site::paired(address, tls, HostPolicy::from_environment(bind_host));
        let office = Arc::new(Office::paired(site, inputs));
        let recovery = Mutex::new(office.workers.start_boxed_recovery(true));
        Arc::new(Self {
            office,
            recovery,
            mount,
            terminal_views: Arc::new(Semaphore::new(64)),
        })
    }

    /// End what this Office holds open for the console's session: the provider panes of plan
    /// sign-ins that nobody can finish once the console is gone.
    pub(crate) async fn stop(&self) {
        let recovery = self.recovery.lock().await.take();
        let stop_recovery = async {
            if let Some(recovery) = recovery {
                let _ = recovery.stop().await;
            }
        };
        let _ = tokio::join!(
            stop_recovery,
            tokio::time::timeout(STOP_TIMEOUT, self.office.plan_logins.stop_all())
        );
    }

    /// Serve `client`, connected from `peer`, and return the stream the session gives the
    /// console in its place.
    pub(crate) fn serve<C>(
        self: &Arc<Self>,
        client: C,
        peer: IpAddr,
    ) -> (DuplexStream, impl Future<Output = ()> + Send + 'static)
    where
        C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (here, console) = tokio::io::duplex(RELAY_BUFFER);
        let paired = self.clone();
        let decide = move |request| {
            let paired = paired.clone();
            async move { paired.answer(request, peer).await }
        };
        (console, relay(client, here, decide))
    }

    async fn answer(&self, mut request: Request<Incoming>, peer: IpAddr) -> Answer {
        // The browser cannot select the framing of the private console socket.
        request.headers_mut().remove(terminal_socket::OUTPUT_FORMAT);
        request.headers_mut().remove(terminal_stream::SELECT_VIEW);
        request.headers_mut().remove(provider_hook::OUTCOME);
        request.headers_mut().remove(session_read::OBSERVATIONS);
        request.headers_mut().remove(session_settings::SELECTION);
        request.headers_mut().remove(tab_layout::SELECTION);
        #[cfg(target_os = "linux")]
        request
            .headers_mut()
            .remove(terminal_wait::SELECT_TERMINAL_WAIT);
        #[cfg(target_os = "linux")]
        request
            .headers_mut()
            .remove(terminal_wait::INPUT_WAIT_HANDOFF);
        #[cfg(target_os = "linux")]
        request.headers_mut().remove(terminal_resize::SELECT_RESIZE);
        terminal_output::strip_internal(request.headers_mut());
        // A claimed route is answered at every address the console served it at.
        let route = self.mount.route(request.uri().path());
        if provider_hook::requested(request.method(), &route) {
            return Answer::ProviderHook(request);
        }
        if session_read::detail_requested(request.method(), &route) {
            return Answer::SessionDetail(request);
        }
        if let Some(setting) =
            reverie_contracts::session_settings_api::Setting::at(request.method().as_str(), &route)
        {
            return Answer::SessionSetting(request, setting);
        }
        if tab_layout::requested(request.method(), &route) {
            return Answer::TabLayout(request);
        }
        if terminal_socket::requested(&route, &request) {
            return Answer::TerminalSocket(request, Some(self.office.office_terminals.clone()));
        }
        if terminal_stream::requested(&route, &request) {
            return Answer::TerminalStream(
                request,
                terminal_stream::Stream::new(
                    self.office.office_terminals.clone(),
                    self.terminal_views.clone(),
                ),
            );
        }
        #[cfg(target_os = "linux")]
        if terminal_resize::requested(request.method(), &route) {
            return Answer::TerminalResize(request, self.office.office_terminals.clone());
        }
        if let Some(route) = terminal_output::Route::at(request.method(), &route) {
            return Answer::TerminalOutput(request, self.office.office_terminals.clone(), route);
        }
        #[cfg(target_os = "linux")]
        if terminal_wait::requested(request.method(), &route) {
            return Answer::TerminalWait(request, self.office.office_terminals.clone());
        }
        let answered = match claim(request.method(), &route) {
            None => false,
            Some(Claim::Every) => true,
            Some(Claim::Owner) => {
                self.office
                    .primary_owner(request.method(), request.headers())
                    .await
            }
            Some(Claim::BrowserCookie) => self.office.has_console_input_cookie(request.headers()),
        };
        if !answered {
            return Answer::Console(request);
        }
        let moved = (route != request.uri().path()).then(|| route.into_owned());
        if let Some(route) = moved {
            let Some(uri) = routed(request.uri(), &route) else {
                return Answer::Console(request);
            };
            *request.uri_mut() = uri;
        }
        // Sign-in and account routes keep the console's admission of every kind of caller.
        if let Some(route) = account_routes::Route::at(request.method(), request.uri().path()) {
            return Answer::Native(self.office.console_account(route, request, peer).await);
        }
        // Terminal management asks the terminal owner this front holds.
        if let Some(route) = super::mux::Manage::at(request.method(), request.uri().path()) {
            return Answer::Native(self.office.manage_terminals(route, request.headers()).await);
        }
        // Claimed routes are browser routes. They skip the worker and hook parsers, which match
        // some paths before headers. This listener sets no deadline on an answer, so the
        // standalone lifetime extension does not apply.
        let (extend, _) = mpsc::channel(1);
        Answer::Native(
            self.office
                .route_browser(request, &extend)
                .await
                .unwrap_or_else(Problem::reply),
        )
    }
}

/// The request's address with the path the console routes it at.
fn routed(uri: &Uri, route: &str) -> Option<Uri> {
    match uri.query() {
        Some(query) => format!("{route}?{query}").parse().ok(),
        None => route.parse().ok(),
    }
}

/// Who Rust answers on a listed route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// Every caller. A console under the paired front has no handler; Rust gives every refusal.
    Every,
    /// The signed-in primary owner. The console still answers other callers.
    Owner,
    /// A browser using only its Office cookie. Legacy console authentication remains available.
    BrowserCookie,
}

/// The routes the paired front answers in Rust. A route is listed only once the console keeps
/// no state of its own for it, so both answer from the same files. Keep this list and
/// `docs/typescript-migration.md` in step.
pub(crate) fn claim(method: &Method, path: &str) -> Option<Claim> {
    CLAIMED
        .iter()
        .find(|(listed, pattern, _)| listed == method && matches(pattern, path))
        .map(|(_, _, claim)| *claim)
}

/// Exact paths, or a `*` segment standing for one non-empty path segment.
const CLAIMED: &[(Method, &str, Claim)] = &[
    (Method::GET, "/api/input-identity", Claim::BrowserCookie),
    // Sign-in, the signed-in person, password, second factor and remembered devices. Rust holds
    // the accounts and the browser sessions, and applies the console's policy for every kind
    // of caller (`paired/console.rs`), so a signed-out browser, an agent and an invited person
    // get the console's answers.
    (Method::GET, "/api/office/me", Claim::Every),
    (Method::GET, "/api/owner/status", Claim::Every),
    (Method::GET, "/api/owner/devices", Claim::Every),
    (Method::DELETE, "/api/owner/devices/*", Claim::Every),
    (Method::POST, "/api/owner/setup", Claim::Every),
    (Method::POST, "/api/owner/login", Claim::Every),
    (Method::POST, "/api/owner/login/second-factor", Claim::Every),
    (Method::POST, "/api/owner/password", Claim::Every),
    (Method::POST, "/api/owner/logout", Claim::Every),
    (Method::POST, "/api/owner/logout-everywhere", Claim::Every),
    (Method::POST, "/api/owner/2fa/start", Claim::Every),
    (Method::POST, "/api/owner/2fa/confirm", Claim::Every),
    (Method::POST, "/api/owner/2fa/disable", Claim::Every),
    (Method::POST, "/api/owner/recovery-codes", Claim::Every),
    // The owner's page of one employee's journal, read from the journal database.
    (
        Method::GET,
        "/api/company/employees/*/journal",
        Claim::Every,
    ),
    // Which sessions each plan carries, from the catalogue, saved sessions and roster.
    (
        Method::GET,
        reverie_contracts::subscription_profiles_v1::ALLOCATIONS_PATH,
        Claim::Every,
    ),
    // Plan sign-ins on the Plans page. The one registry of running sign-ins is this Office's:
    // the console holds none, and its plan fallback reads the time of each finished sign-in from
    // the record this Office writes (`plan_sign_ins`). Only the owner as the owner is admitted.
    (Method::POST, "/api/plans/accounts/*/login", Claim::Every),
    (Method::POST, "/api/plans/login-all", Claim::Every),
    (Method::GET, "/api/plans/logins/*", Claim::Every),
    (Method::POST, "/api/plans/logins/*/code", Claim::Every),
    (Method::DELETE, "/api/plans/logins/*", Claim::Every),
    // Expert templates, hiring settings and one employee's hiring permission, from
    // `experts.json` under its lock. The console's hiring code reads the same file again for
    // every decision through the same store. Hiring and hire requests stay with the console.
    (Method::GET, "/api/experts", Claim::Every),
    (Method::GET, "/api/experts/*", Claim::Every),
    (Method::PUT, "/api/experts/*", Claim::Every),
    (Method::DELETE, "/api/experts/*", Claim::Every),
    (Method::PUT, "/api/experts-settings", Claim::Every),
    (
        Method::PATCH,
        "/api/experts-settings/hiring-limits",
        Claim::Every,
    ),
    (
        Method::GET,
        "/api/company/employees/*/hiring-permission",
        Claim::Every,
    ),
    (
        Method::PUT,
        "/api/company/employees/*/hiring-permission",
        Claim::Every,
    ),
    // The Board, from `board.json` under its lock, for the owner and for agents by their
    // employee's grants and seats (`board.rs`). The console still writes the same file for
    // assignment status and looks for another writer's revision before each read, so both
    // answer from one Board. `GET /api/board` and `GET /api/board/capabilities` stay with
    // the console: they project live terminals, plan rows and the laptop CLI's commands.
    (Method::GET, "/api/board/identity", Claim::Every),
    (Method::GET, "/api/board/issue-context", Claim::Every),
    (Method::GET, "/api/board/waiting", Claim::Every),
    (Method::GET, "/api/board/issues", Claim::Every),
    (Method::GET, "/api/board/issues/*", Claim::Every),
    (Method::GET, "/api/board/decisions/*", Claim::Every),
    (Method::GET, "/api/board/milestones", Claim::Every),
    (Method::GET, "/api/board/wins", Claim::Every),
    (Method::GET, "/api/board/blockers", Claim::Every),
    (Method::GET, "/api/board/marks", Claim::Every),
    (Method::GET, "/api/board/agents/*", Claim::Every),
    (Method::GET, "/api/board/polls/*/*/note", Claim::Every),
    (Method::POST, "/api/board/issues", Claim::Every),
    (Method::PATCH, "/api/board/issues/*", Claim::Every),
    (Method::POST, "/api/board/issues/*/track", Claim::Every),
    (Method::POST, "/api/board/milestones", Claim::Every),
    (Method::PATCH, "/api/board/milestones/*", Claim::Every),
    (Method::POST, "/api/board/wins", Claim::Every),
    (Method::POST, "/api/board/blockers", Claim::Every),
    (Method::POST, "/api/board/blockers/*/clear", Claim::Every),
    (Method::PUT, "/api/board/marks", Claim::Every),
    (Method::POST, "/api/board/decisions", Claim::Every),
    (Method::PATCH, "/api/board/decisions/*", Claim::Every),
    (Method::POST, "/api/board/decisions/*/choose", Claim::Every),
    (Method::POST, "/api/board/decisions/*/clear", Claim::Every),
    (Method::PUT, "/api/board/agents/*", Claim::Every),
    (Method::PUT, "/api/board/polls/*/*/note", Claim::Every),
    (Method::POST, "/api/board/import", Claim::Every),
    // Chat reads from the committed chat database, which the console writes before it
    // announces a change. Invited people and agents still read these through the console.
    // Terminal management: the registered sessions with their statistics, reconciliation with
    // tmux, the statistics sampler and ending a session, from the terminal owner this front
    // holds (`mux.rs`). The console sees each change in the owner's events and published state.
    (Method::GET, "/api/mux-sessions", Claim::Every),
    (Method::POST, "/api/mux-sessions/reconcile", Claim::Every),
    (Method::POST, "/api/mux-sessions/stats/start", Claim::Every),
    (Method::POST, "/api/mux-sessions/stats/stop", Claim::Every),
    (Method::DELETE, "/api/mux-sessions/*", Claim::Every),
    // The native stream authenticates the owner and keeps its original pane binding.
    (Method::GET, "/api/sessions/*/terminal/stream", Claim::Every),
    (Method::GET, "/api/sessions/*/input-hold", Claim::Every),
    (Method::POST, "/api/sessions/*/input-hold", Claim::Every),
    (Method::GET, "/api/chatrooms/search", Claim::Owner),
    (Method::GET, "/api/chatrooms/retired", Claim::Owner),
    (Method::GET, "/api/chatrooms/phone-status", Claim::Owner),
    (Method::GET, "/api/chatrooms/*/history/*", Claim::Owner),
    (Method::GET, "/api/chatrooms/*/emotes", Claim::Owner),
    (Method::GET, "/api/chatrooms/*/emotes/*/image", Claim::Owner),
    (Method::GET, "/api/chatrooms/*/files/*", Claim::Owner),
];

fn matches(pattern: &str, path: &str) -> bool {
    let mut wanted = pattern.split('/');
    let mut given = path.split('/');
    loop {
        match (wanted.next(), given.next()) {
            (None, None) => return true,
            (Some("*"), Some(segment)) if !segment.is_empty() => {}
            (Some(expected), Some(segment)) if expected == segment => {}
            _ => return false,
        }
    }
}

mod aliases;
mod console;
mod provider_hook;
mod session_read;
mod session_settings;
mod tab_layout;
mod terminal_output;
#[cfg(target_os = "linux")]
mod terminal_resize;
mod terminal_socket;
mod terminal_stream;
#[cfg(target_os = "linux")]
mod terminal_wait;

pub(crate) use aliases::Mount;

#[cfg(test)]
mod tests;
