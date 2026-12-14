//! Standalone browser authentication and Office identity over the installed data store.
mod account;
mod board;
mod headers;
mod journal;
pub(crate) mod mutations;
mod people;
mod rooms;
mod setup;

use self::{
    account::{Accounts, login::Login},
    headers::{BrowserHeaders, Site},
};
use crate::{owner_identity, supervisor::Signals, tls::TlsFiles};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body, Bytes, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use reverie_owner_sessions::{MAX_AGE_SECONDS, OfficeSessions};
use reverie_store::owner_account::{
    Policy,
    manage_factor::browser::{Change, Input as FactorInput},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{convert::Infallible, io, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream},
    sync::Mutex,
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

const CONNECTION_LIMIT: usize = 64;
const MAX_BODY: usize = 16 * 1024;
const FRONT_TIMEOUT: Duration = Duration::from_secs(5);
type Reply = Response<Full<Bytes>>;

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
    reader: owner_identity::Reader,
    sessions: Arc<Mutex<OfficeSessions>>,
    auth: Arc<Mutex<Accounts>>,
    structured_decision_writes: bool,
}

impl Office {
    fn new(address: SocketAddr, root: PathBuf, tls: bool, setup: setup::Gate) -> Self {
        let sessions = Arc::new(Mutex::new(OfficeSessions::default()));
        let structured_decision_writes = reverie_store::board::structured_decision_writes(&root);
        Self {
            site: Site::new(address, tls),
            reader: owner_identity::Reader::with_setup(
                Some(root.clone()),
                setup.clone(),
                Policy::Enforce,
            ),
            auth: Arc::new(Mutex::new(Accounts::new(root, sessions.clone(), setup))),
            sessions,
            structured_decision_writes,
        }
    }

    async fn route(&self, request: Request<Incoming>) -> Result<Reply, Problem> {
        if request.uri().scheme().is_some() || request.uri().authority().is_some() {
            return Err(Problem::new(400, "Use an Office request path"));
        }
        if let Some(route) = people::Route::at(request.method(), request.uri().path()) {
            return self.people(route, request).await;
        }
        let proof = self.site.admit(request.headers())?;
        if let Some(route) = journal::Route::at(request.method(), request.uri()) {
            return Ok(self.employee_journal(route, proof).await);
        }
        if let Some(route) = rooms::Route::at(request.method(), request.uri()) {
            return self.office_room(route, proof).await;
        }
        if let Some(route) = board::Route::at(request.method(), request.uri()) {
            return self.office_board(route, proof).await;
        }
        if let Some(route) = board::WriteRoute::at(request.method(), request.uri()) {
            let browser = self.board_writer(proof).await?;
            return self.write_board(route?, browser, request).await;
        }
        if let (&Method::POST, Some(change)) =
            (request.method(), factor_change(request.uri().path()))
        {
            if !proof.same_origin {
                return Err(Problem::ORIGIN);
            }
            let browser = self.device_access(proof.token).await?;
            return self.factor(browser, change, request).await;
        }
        match (request.method(), request.uri().path()) {
            (&Method::GET, "/api/office/me") => self.me(proof.token).await,
            (&Method::GET, "/api/owner/status") => self.status(proof.token).await,
            (&Method::GET, "/api/owner/devices") => self.devices(proof.token).await,
            (&Method::DELETE, path) => self.revoke_device(proof, path).await,
            (&Method::POST, "/api/owner/setup") => {
                if !proof.same_origin {
                    return Err(Problem::ORIGIN);
                }
                self.first_setup(request).await
            }
            (&Method::POST, "/api/owner/login") => {
                let device = proof.device.map(str::to_owned);
                let input = read_json(request).await?;
                self.login(move |auth| auth.password(input, device, None))
                    .await
            }
            (&Method::POST, "/api/owner/login/second-factor") => {
                let input = read_json(request).await?;
                self.login(move |auth| auth.second_factor(input, None))
                    .await
            }
            (&Method::POST, "/api/owner/password") => {
                if !proof.same_origin {
                    return Err(Problem::ORIGIN);
                }
                let browser = self.current_browser(proof.token).await?;
                let device = proof.device.map(str::to_owned);
                self.change_password(browser, device, request).await
            }
            (&Method::POST, "/api/owner/logout-everywhere") => self.logout_everywhere(proof).await,
            (&Method::POST, "/api/owner/logout") => self.logout(proof).await,
            _ => Err(Problem::new(404, "Office route is unavailable")),
        }
    }

    async fn me(&self, token: Option<&str>) -> Result<Reply, Problem> {
        let mut sessions = self.sessions.lock().await;
        let (status, body) = owner_identity::identify_http(&self.reader, &mut sessions, token)
            .await
            .into_http()
            .map_err(|_| Problem::UNAVAILABLE)?;
        Ok(response(status, body))
    }

    async fn status(&self, token: Option<&str>) -> Result<Reply, Problem> {
        let mut sessions = self.sessions.lock().await;
        let output = owner_identity::account_status(&self.reader, &mut sessions, token, &[], None)
            .await
            .map_err(|_| Problem::UNAVAILABLE)?;
        serialize_success(output)
    }

    async fn first_setup(&self, request: Request<Incoming>) -> Result<Reply, Problem> {
        let input = read_json(request).await?;
        let token = self
            .run_account(move |auth| auth.setup(input, None))
            .await?;
        let mut reply = success(json!({ "created": true }));
        with_cookie(
            &mut reply,
            self.site.session_cookie(&token, MAX_AGE_SECONDS),
        )?;
        Ok(reply)
    }

    async fn devices(&self, token: Option<&str>) -> Result<Reply, Problem> {
        let mut sessions = self.sessions.lock().await;
        let result = owner_identity::devices(&self.reader, &mut sessions, token, &[]).await?;
        serialize_success(result)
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

    async fn change_password(
        &self,
        browser: owner_identity::CurrentStatus,
        device: Option<String>,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let input = read_json(request).await?;
        let token = self
            .run_account(move |auth| auth.change_password(browser, input, device, None))
            .await?;
        let mut reply = success(json!({ "changed": true }));
        with_cookie(
            &mut reply,
            self.site.session_cookie(&token, MAX_AGE_SECONDS),
        )?;
        Ok(reply)
    }

    async fn factor(
        &self,
        browser: owner_identity::CurrentStatus,
        change: Change,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let input = if matches!(change, Change::Begin) && request.body().is_end_stream() {
            FactorInput::default()
        } else {
            read_json(request).await?
        };
        let result = self
            .run_account(move |auth| auth.change_factor(browser, change, input, None))
            .await?;
        serialize_success(result)
    }

    async fn logout_everywhere(&self, proof: BrowserHeaders<'_>) -> Result<Reply, Problem> {
        if !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        let browser = self.device_access(proof.token).await?;
        self.run_account(move |auth| auth.sign_out_everywhere(browser, None))
            .await?;
        let mut reply = success(json!({ "signedOut": true }));
        with_cookie(&mut reply, self.site.session_cookie("", 0))?;
        with_cookie(&mut reply, self.site.device_cookie("", 0))?;
        Ok(reply)
    }

    async fn revoke_device(&self, proof: BrowserHeaders<'_>, path: &str) -> Result<Reply, Problem> {
        let id = path
            .strip_prefix("/api/owner/devices/")
            .filter(|id| valid_device_id(id))
            .ok_or(Problem::new(404, "Office route is unavailable"))?;
        if !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        let current = self.device_access(proof.token).await?;
        let id = id.to_owned();
        self.run_account(move |auth| auth.revoke_device(current, id, None))
            .await?;
        Ok(success(json!({ "revoked": true })))
    }

    async fn run_account<T: Send + 'static>(
        &self,
        run: impl FnOnce(&mut Accounts) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        run_account(&self.auth, run).await
    }

    async fn login(
        &self,
        verify: impl FnOnce(&mut Accounts) -> Result<Login, Problem> + Send + 'static,
    ) -> Result<Reply, Problem> {
        let login = self.run_account(verify).await?;
        let data = match login.challenge {
            Some(challenge) => json!({ "next": login.next, "challenge": challenge }),
            None => json!({ "next": login.next }),
        };
        let mut reply = success(data);
        if let Some(token) = login.session {
            with_cookie(
                &mut reply,
                self.site.session_cookie(&token, MAX_AGE_SECONDS),
            )?;
        }
        if let Some(device) = login.device {
            with_cookie(
                &mut reply,
                self.site
                    .device_cookie(&device.cookie, device.max_age_seconds),
            )?;
        }
        Ok(reply)
    }

    async fn logout(&self, proof: BrowserHeaders<'_>) -> Result<Reply, Problem> {
        if !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        if let Some(token) = proof.token {
            self.sessions.lock().await.revoke_browser(token);
        }
        let mut reply = success(json!({ "signedOut": true }));
        with_cookie(&mut reply, self.site.session_cookie("", 0))?;
        Ok(reply)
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

fn factor_change(path: &str) -> Option<Change> {
    match path {
        "/api/owner/2fa/start" => Some(Change::Begin),
        "/api/owner/2fa/confirm" => Some(Change::Confirm),
        "/api/owner/2fa/disable" => Some(Change::Disable),
        "/api/owner/recovery-codes" => Some(Change::Rotate),
        _ => None,
    }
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
    let body = timeout(
        FRONT_TIMEOUT,
        Limited::new(request.into_body(), limit).collect(),
    )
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

fn response(status: u16, body: String) -> Reply {
    let mut reply = Response::new(Full::new(Bytes::from(body)));
    *reply.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = reply.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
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
    let service = service_fn(move |request| {
        let office = office.clone();
        async move { Ok::<_, Infallible>(office.route(request).await.unwrap_or_else(Problem::reply)) }
    });
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(FRONT_TIMEOUT)
        .max_buf_size(32 * 1024)
        .max_headers(48);
    let connection = builder.serve_connection(TokioIo::new(stream), service);
    let _ = timeout(Duration::from_secs(30), connection).await;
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
    let root = timeout(
        FRONT_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            let root = root.canonicalize()?;
            if !root.metadata()?.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Office data must be a directory",
                ));
            }
            let _ = startup_setup.available(&root);
            Ok(root)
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
    let office = Arc::new(Office::new(address, root, tls.is_some(), setup));
    reverie_diagnostics::stdout(format!("{}://{address}\n", office.site.scheme()).as_bytes())?;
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
    tasks.shutdown().await;
    let _ = timeout(FRONT_TIMEOUT, office.auth.lock()).await;
    Ok(0)
}
