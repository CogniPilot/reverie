//! Sign-in, password, second-factor and remembered-device routes.
//!
//! One set of handlers answers the standalone Office and the paired front. Each applies the
//! request rules the console's own handlers applied, in the console's order, so a paired
//! caller gets the status and text the console gave.
use super::{
    Accounts, MAX_AGE_SECONDS, Office, Problem, Reply,
    account::login::Login,
    headers::{BrowserHeaders, Cookies},
    json_reply, owner_identity, read_json, response, serialize_success, success, valid_device_id,
    with_cookie,
};
use hyper::{Method, Request, body::Body, body::Incoming};
use reverie_store::owner_account::manage_factor::browser::{Change, Input as FactorInput};
use serde_json::json;
use std::net::IpAddr;
use zeroize::Zeroizing;

mod input_identity;

const HUMAN: Problem = Problem::new(403, "Use your human login");
const SETUP_ORIGIN: Problem =
    Problem::new(403, "Setup must come from this console in your browser");

pub(super) enum Route {
    Me,
    InputIdentity,
    Status,
    Devices,
    RevokeDevice(String),
    Setup,
    Login,
    SecondFactor,
    Password,
    LogoutEverywhere,
    Logout,
    Factor(Change),
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        Some(match (method.as_str(), path) {
            ("GET", "/api/office/me") => Self::Me,
            ("GET", "/api/input-identity") => Self::InputIdentity,
            ("GET", "/api/owner/status") => Self::Status,
            ("GET", "/api/owner/devices") => Self::Devices,
            ("POST", "/api/owner/setup") => Self::Setup,
            ("POST", "/api/owner/login") => Self::Login,
            ("POST", "/api/owner/login/second-factor") => Self::SecondFactor,
            ("POST", "/api/owner/password") => Self::Password,
            ("POST", "/api/owner/logout-everywhere") => Self::LogoutEverywhere,
            ("POST", "/api/owner/logout") => Self::Logout,
            ("POST", "/api/owner/2fa/start") => Self::Factor(Change::Begin),
            ("POST", "/api/owner/2fa/confirm") => Self::Factor(Change::Confirm),
            ("POST", "/api/owner/2fa/disable") => Self::Factor(Change::Disable),
            ("POST", "/api/owner/recovery-codes") => Self::Factor(Change::Rotate),
            ("DELETE", path) => Self::RevokeDevice(
                path.strip_prefix("/api/owner/devices/")
                    .filter(|id| !id.is_empty() && !id.contains('/'))?
                    .to_owned(),
            ),
            _ => return None,
        })
    }

    pub(super) fn method(&self) -> &'static str {
        match self {
            Self::Me | Self::InputIdentity | Self::Status | Self::Devices => "GET",
            Self::RevokeDevice(_) => "DELETE",
            _ => "POST",
        }
    }

    /// The console's route pattern, which the Office access lists name.
    pub(super) fn pattern(&self) -> &'static str {
        match self {
            Self::Me => "/api/office/me",
            Self::InputIdentity => "/api/input-identity",
            Self::Status => "/api/owner/status",
            Self::Devices => "/api/owner/devices",
            Self::RevokeDevice(_) => "/api/owner/devices/:id",
            Self::Setup => "/api/owner/setup",
            Self::Login => "/api/owner/login",
            Self::SecondFactor => "/api/owner/login/second-factor",
            Self::Password => "/api/owner/password",
            Self::LogoutEverywhere => "/api/owner/logout-everywhere",
            Self::Logout => "/api/owner/logout",
            Self::Factor(Change::Begin) => "/api/owner/2fa/start",
            Self::Factor(Change::Confirm) => "/api/owner/2fa/confirm",
            Self::Factor(Change::Disable) => "/api/owner/2fa/disable",
            Self::Factor(Change::Rotate) => "/api/owner/recovery-codes",
        }
    }
}

/// What an account handler knows of its caller.
pub(super) struct Caller {
    pub(super) token: Option<Zeroizing<String>>,
    pub(super) device: Option<String>,
    /// The request names this site as its `Origin`.
    pub(super) same_origin: bool,
    /// Another origin sent the request, or its browser reports a cross-site fetch.
    pub(super) cross_site: bool,
    /// Agent, service, worker or Basic credentials travel with the request.
    pub(super) mixed: bool,
    pub(super) cookies: Cookies,
    /// The client's address, for retry buckets, the setup limit and audit lines.
    pub(super) source: Option<IpAddr>,
}

impl Caller {
    /// A standalone request the site has admitted: same-origin or without an `Origin`, and
    /// carrying no other credential.
    pub(super) fn admitted(proof: &BrowserHeaders<'_>, cookies: Cookies) -> Self {
        Self {
            token: proof.token.map(|token| Zeroizing::new(token.to_owned())),
            device: proof.device.map(str::to_owned),
            same_origin: proof.same_origin,
            cross_site: false,
            mixed: false,
            cookies,
            source: None,
        }
    }

    pub(super) fn token(&self) -> Option<&str> {
        self.token.as_deref().map(String::as_str)
    }

    /// An account read tells an agent the public flags, and refuses one that also holds a
    /// browser session.
    fn reads(&self) -> Result<(), Problem> {
        if self.mixed && self.token.is_some() {
            return Err(HUMAN);
        }
        self.this_site()
    }

    fn human(&self) -> Result<(), Problem> {
        if self.mixed {
            return Err(HUMAN);
        }
        self.this_site()
    }

    fn this_site(&self) -> Result<(), Problem> {
        if self.cross_site {
            return Err(Problem::ORIGIN);
        }
        Ok(())
    }

    fn this_console(&self) -> Result<(), Problem> {
        if !self.same_origin {
            return Err(Problem::ORIGIN);
        }
        Ok(())
    }
}

impl Office {
    pub(super) async fn account(
        &self,
        route: Route,
        caller: Caller,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        match route {
            Route::Me => self.me(&caller).await,
            Route::InputIdentity => self.input_identity(&caller).await,
            Route::Status => {
                caller.reads()?;
                self.status(caller.token()).await
            }
            Route::Devices => {
                caller.reads()?;
                self.devices(caller.token()).await
            }
            Route::Logout => self.logout(&caller).await,
            route => {
                caller.human()?;
                self.account_write(route, caller, request).await
            }
        }
    }

    async fn account_write(
        &self,
        route: Route,
        caller: Caller,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let source = caller.source;
        match route {
            Route::Setup => {
                if !caller.same_origin {
                    return Err(SETUP_ORIGIN);
                }
                self.first_setup(&caller, request).await
            }
            Route::Login => {
                let input = read_json(request).await?;
                let device = caller.device.clone();
                self.login(&caller, move |auth| auth.password(input, device, source))
                    .await
            }
            Route::SecondFactor => {
                let input = read_json(request).await?;
                self.login(&caller, move |auth| auth.second_factor(input, source))
                    .await
            }
            Route::Password => {
                caller.this_console()?;
                let browser = self.current_browser(caller.token()).await?;
                self.change_password(browser, &caller, request).await
            }
            Route::LogoutEverywhere => self.logout_everywhere(&caller).await,
            Route::Factor(change) => {
                let browser = self.unrestricted(&caller).await?;
                self.factor(browser, change, source, request).await
            }
            Route::RevokeDevice(id) => self.revoke_device(&caller, id).await,
            Route::Me | Route::InputIdentity | Route::Status | Route::Devices | Route::Logout => {
                Err(Problem::new(404, "Office route is unavailable"))
            }
        }
    }

    /// The signed-in person, on a request from this console, past any one-time password.
    async fn unrestricted(
        &self,
        caller: &Caller,
    ) -> Result<owner_identity::CurrentStatus, Problem> {
        caller.this_console()?;
        self.device_access(caller.token()).await
    }

    async fn me(&self, caller: &Caller) -> Result<Reply, Problem> {
        let mut sessions = self.sessions.lock().await;
        let (status, body) =
            owner_identity::identify_http(&self.reader, &mut sessions, caller.token())
                .await
                .into_http()
                .map_err(|_| Problem::UNAVAILABLE)?;
        drop(sessions);
        // The console named the person first, then refused one who also sent another credential.
        if status == 200 {
            caller.human()?;
        }
        Ok(response(status, body))
    }

    async fn status(&self, token: Option<&str>) -> Result<Reply, Problem> {
        let mut sessions = self.sessions.lock().await;
        let output = owner_identity::account_status(&self.reader, &mut sessions, token, &[], None)
            .await
            .map_err(|_| Problem::UNAVAILABLE)?;
        serialize_success(output)
    }

    async fn devices(&self, token: Option<&str>) -> Result<Reply, Problem> {
        let mut sessions = self.sessions.lock().await;
        let result = owner_identity::devices(&self.reader, &mut sessions, token, &[]).await?;
        serialize_success(result)
    }

    async fn first_setup(
        &self,
        caller: &Caller,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let input = read_json(request).await?;
        let source = caller.source;
        let token = self
            .run_account(move |auth| auth.setup(input, source))
            .await?;
        let mut reply = success(json!({ "created": true }));
        with_cookie(&mut reply, caller.cookies.session(&token, MAX_AGE_SECONDS))?;
        Ok(reply)
    }

    async fn change_password(
        &self,
        browser: owner_identity::CurrentStatus,
        caller: &Caller,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let input = read_json(request).await?;
        let (device, source) = (caller.device.clone(), caller.source);
        let token = self
            .run_account(move |auth| auth.change_password(browser, input, device, source))
            .await?;
        let mut reply = success(json!({ "changed": true }));
        with_cookie(&mut reply, caller.cookies.session(&token, MAX_AGE_SECONDS))?;
        Ok(reply)
    }

    async fn factor(
        &self,
        browser: owner_identity::CurrentStatus,
        change: Change,
        source: Option<IpAddr>,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let input = if matches!(change, Change::Begin) && request.body().is_end_stream() {
            FactorInput::default()
        } else {
            read_json(request).await?
        };
        let result = self
            .run_account(move |auth| auth.change_factor(browser, change, input, source))
            .await?;
        serialize_success(result)
    }

    async fn logout_everywhere(&self, caller: &Caller) -> Result<Reply, Problem> {
        let browser = self.unrestricted(caller).await?;
        let source = caller.source;
        self.run_account(move |auth| auth.sign_out_everywhere(browser, source))
            .await?;
        let mut reply = success(json!({ "signedOut": true }));
        with_cookie(&mut reply, caller.cookies.session("", 0))?;
        with_cookie(&mut reply, caller.cookies.device("", 0))?;
        Ok(reply)
    }

    async fn revoke_device(&self, caller: &Caller, id: String) -> Result<Reply, Problem> {
        caller.this_console()?;
        if !valid_device_id(&id) {
            return Err(Problem::new(404, "No such device"));
        }
        let current = self.device_access(caller.token()).await?;
        let source = caller.source;
        self.run_account(move |auth| auth.revoke_device(current, id, source))
            .await?;
        Ok(success(json!({ "revoked": true })))
    }

    async fn login(
        &self,
        caller: &Caller,
        verify: impl FnOnce(&mut Accounts) -> Result<Login, Problem> + Send + 'static,
    ) -> Result<Reply, Problem> {
        let login = self.run_account(verify).await?;
        let data = match login.challenge {
            Some(challenge) => json!({ "next": login.next, "challenge": challenge }),
            None => json!({ "next": login.next }),
        };
        let mut reply = success(data);
        if let Some(token) = login.session {
            with_cookie(&mut reply, caller.cookies.session(&token, MAX_AGE_SECONDS))?;
        }
        if let Some(device) = login.device {
            with_cookie(
                &mut reply,
                caller
                    .cookies
                    .device(&device.cookie, device.max_age_seconds),
            )?;
        }
        Ok(reply)
    }

    /// End this browser's session. A request that carries no session ends none, so it needs
    /// no origin; one that does must come from this console.
    async fn logout(&self, caller: &Caller) -> Result<Reply, Problem> {
        if let Some(token) = caller.token() {
            caller.this_console()?;
            let mut sessions = self.sessions.lock().await;
            let previous = sessions.revocations();
            sessions.revoke_browser(token);
            self.end_revoked(&sessions, previous);
        }
        let mut reply = success(json!({ "signedOut": true }));
        with_cookie(&mut reply, caller.cookies.session("", 0))?;
        Ok(reply)
    }
}

/// A refusal the console's policy hook gave, which carries the console's error code.
pub(super) fn policy_refusal(status: u16, error: &str, code: &str) -> Reply {
    json_reply(
        status,
        &json!({ "success": false, "error": error, "errorCode": code }),
    )
}
