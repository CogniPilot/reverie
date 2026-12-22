//! The Office sign-in steps a browser performs, driven from a terminal.
use super::console::Console;
use crate::{OfficeRequest, ReadError, RequestMethod, SessionReply, human_cookie, request_origin};
use serde::Deserialize;
use std::fmt::Write as _;
use zeroize::Zeroizing;

const LOGIN: &str = "/api/owner/login";
const SECOND_FACTOR: &str = "/api/owner/login/second-factor";
const PASSWORD: &str = "/api/owner/password";
const LOGOUT: &str = "/api/owner/logout";
const CHANGE_ATTEMPTS: usize = 3;

/// One sign-in request. The reply carries the cookies the Office set.
pub(super) type Transport<'a> =
    dyn FnMut(OfficeRequest<'_>) -> Result<SessionReply, ReadError> + 'a;

/// Why a sign-in command stopped, with the text and exit status to show.
#[derive(Debug)]
pub(super) struct Refusal {
    pub(super) code: &'static str,
    pub(super) message: String,
    pub(super) status: u8,
    /// The HTTP status when the Office itself refused the request.
    pub(super) http: Option<u16>,
}

impl Refusal {
    pub(super) fn new(code: &'static str, message: &str, status: u8) -> Self {
        Self {
            code,
            message: message.to_owned(),
            status,
            http: None,
        }
    }

    fn invalid() -> Self {
        Self::new(crate::INVALID.0, crate::INVALID.1, 4)
    }

    fn office(error: ReadError) -> Self {
        let (http, message) = match error {
            ReadError::Api(status, message) => (status, message),
            ReadError::Status(status) => (
                status,
                format!("The Office refused the request (HTTP {status})"),
            ),
            ReadError::Unavailable => {
                return Self::new(
                    "unavailable",
                    "Could not reach the Office. Check REVERIE_API_URL and the connection",
                    4,
                );
            }
        };
        Self {
            code: "refused",
            message,
            status: if (400..500).contains(&http) { 3 } else { 4 },
            http: Some(http),
        }
    }
}

impl From<crate::Failure> for Refusal {
    fn from((code, message): crate::Failure) -> Self {
        Self::new(code, message, 3)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Next {
    Done,
    ChangePassword,
    SecondFactor,
    #[serde(other)]
    Unsupported,
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    data: Step,
}

#[derive(Deserialize)]
struct Step {
    next: Next,
    challenge: Option<String>,
}

/// What the Office asked for next, and the session it issued with that answer.
struct Answer {
    next: Next,
    challenge: Option<String>,
    session: Option<String>,
}

struct Account {
    username: String,
    password: Zeroizing<String>,
    session: String,
}

struct Office<'a, 'b> {
    base: &'a str,
    origin: String,
    send: &'a mut Transport<'b>,
}

impl<'a, 'b> Office<'a, 'b> {
    fn new(base: &'a str, send: &'a mut Transport<'b>) -> Result<Self, Refusal> {
        Ok(Self {
            base,
            origin: request_origin(base)?,
            send,
        })
    }

    /// The Office accepts a human's state change only from its own origin.
    fn post(
        &mut self,
        path: &str,
        session: Option<&str>,
        body: &str,
    ) -> Result<SessionReply, Refusal> {
        let mut headers = vec![("Origin", self.origin.clone())];
        if let Some(session) = session {
            headers.push(("Cookie", session.to_owned()));
        }
        (self.send)(OfficeRequest {
            method: RequestMethod::Post,
            url: &format!("{}{path}", self.base),
            headers: &headers,
            body: Some(body),
        })
        .map_err(Refusal::office)
    }

    fn step(&mut self, path: &str, body: &str) -> Result<Answer, Refusal> {
        let reply = self.post(path, None, body)?;
        let Ok(Envelope {
            success: true,
            data,
        }) = serde_json::from_str(&reply.body)
        else {
            return Err(Refusal::invalid());
        };
        Ok(Answer {
            next: data.next,
            challenge: data.challenge,
            session: session_cookie(&reply.cookies),
        })
    }

    /// End a session this command will not keep. The caller reports its own outcome.
    fn discard(&mut self, session: &str) {
        let _ = self.post(LOGOUT, Some(session), "{}");
    }
}

/// The single `reverie_owner` cookie a reply set, in the form later requests send.
fn session_cookie(cookies: &[String]) -> Option<String> {
    let mut sessions = cookies.iter().filter_map(|cookie| {
        let pair = cookie.split(';').next()?.trim();
        pair.starts_with("reverie_owner=")
            .then(|| human_cookie(pair.as_bytes()).ok())
            .flatten()
    });
    let session = sessions.next()?;
    sessions.next().is_none().then_some(session)
}

/// A JSON object of string fields, kept out of unzeroized intermediate values.
fn body(fields: &[(&str, &str)]) -> Zeroizing<String> {
    let size: usize = fields.iter().map(|(_, value)| value.len() * 6 + 64).sum();
    let mut text = Zeroizing::new(String::with_capacity(size));
    text.push('{');
    for (index, (name, value)) in fields.iter().enumerate() {
        let value = Zeroizing::new(serde_json::to_string(value).unwrap_or_default());
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(text, "{comma}\"{name}\":{}", value.as_str());
    }
    text.push('}');
    text
}

/// An authenticator code is a short run of digits. Anything else is a recovery code.
fn authenticator_code(code: &str) -> bool {
    (6..=8).contains(&code.len()) && code.bytes().all(|byte| byte.is_ascii_digit())
}

/// Ask for the credentials the Office requires and return the session cookie.
pub(super) fn sign_in(
    base: &str,
    console: &mut dyn Console,
    send: &mut Transport<'_>,
) -> Result<String, Refusal> {
    let mut office = Office::new(base, send)?;
    let username = console.line("Username")?;
    let password = console.secret("Password")?;
    if username.is_empty() || password.is_empty() {
        return Err(Refusal::new(
            "invalid_input",
            "Enter a username and a password",
            2,
        ));
    }
    let request = body(&[
        ("username", username.as_str()),
        ("password", password.as_str()),
    ]);
    let mut answer = office.step(LOGIN, &request)?;
    if answer.next == Next::SecondFactor {
        answer = second_factor(&mut office, console, answer.challenge)?;
    }
    match (answer.next, answer.session) {
        (Next::Done, Some(session)) => Ok(session),
        (Next::ChangePassword, Some(session)) => {
            let account = Account {
                username,
                password,
                session,
            };
            change_password(&mut office, console, &account)
        }
        (Next::Unsupported, session) => {
            if let Some(session) = session {
                office.discard(&session);
            }
            Err(Refusal::new(
                "unsupported_step",
                "The Office asked for a sign-in step this command does not know. Sign in with a browser",
                4,
            ))
        }
        _ => Err(Refusal::invalid()),
    }
}

fn second_factor(
    office: &mut Office<'_, '_>,
    console: &mut dyn Console,
    challenge: Option<String>,
) -> Result<Answer, Refusal> {
    let challenge = challenge.ok_or_else(Refusal::invalid)?;
    let typed = Zeroizing::new(console.line("Authenticator code or recovery code")?);
    let code = typed.trim();
    let field = if authenticator_code(code) {
        "code"
    } else {
        "recoveryCode"
    };
    let request = body(&[("challenge", challenge.as_str()), (field, code)]);
    let answer = office.step(SECOND_FACTOR, &request)?;
    if answer.next == Next::SecondFactor {
        return Err(Refusal::invalid());
    }
    Ok(answer)
}

/// Replace a one-time password, as the browser's sign-in page does.
fn change_password(
    office: &mut Office<'_, '_>,
    console: &mut dyn Console,
    account: &Account,
) -> Result<String, Refusal> {
    if !console.interactive() {
        office.discard(&account.session);
        return Err(Refusal::new(
            "password_change_required",
            "This account still has a one-time password. Run reverie login in a terminal to replace it, or sign in with a browser",
            3,
        ));
    }
    console.note(
        "This account still has a one-time password. Choose your login username and a new password of at least 12 characters.",
    );
    for _ in 0..CHANGE_ATTEMPTS {
        match replace_password(office, console, account) {
            Ok(Some(session)) => return Ok(session),
            Ok(None) => {}
            Err(refusal) => {
                office.discard(&account.session);
                return Err(refusal);
            }
        }
    }
    office.discard(&account.session);
    Err(Refusal::new(
        "password_unchanged",
        "The password was not changed. Run reverie login to try again",
        3,
    ))
}

/// One attempt. `None` means the entry was refused and may be corrected.
fn replace_password(
    office: &mut Office<'_, '_>,
    console: &mut dyn Console,
    account: &Account,
) -> Result<Option<String>, Refusal> {
    let typed = console.line(&format!("Login username [{}]", account.username))?;
    let username = if typed.is_empty() {
        &account.username
    } else {
        &typed
    };
    let next = console.secret("New password")?;
    if *next != *console.secret("Repeat the new password")? {
        console.note("The two passwords differ.");
        return Ok(None);
    }
    let request = body(&[
        ("current", account.password.as_str()),
        ("next", next.as_str()),
        ("username", username.as_str()),
    ]);
    match office.post(PASSWORD, Some(&account.session), &request) {
        Ok(reply) => session_cookie(&reply.cookies)
            .map(Some)
            .ok_or_else(Refusal::invalid),
        Err(refusal) if matches!(refusal.http, Some(400 | 409)) => {
            console.note(&refusal.message);
            Ok(None)
        }
        Err(refusal) => Err(refusal),
    }
}

/// Ask the Office to end a session. An unknown session has already ended.
pub(super) fn sign_out(base: &str, session: &str, send: &mut Transport<'_>) -> Result<(), Refusal> {
    match Office::new(base, send)?.post(LOGOUT, Some(session), "{}") {
        Err(refusal) if refusal.http != Some(401) => Err(refusal),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
