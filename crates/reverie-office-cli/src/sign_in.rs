//! Sign a human in from a terminal and keep the session for later commands.
//!
//! A session piped with `--session-stdin` always wins. An employee proves itself
//! with its own credential, so a process the Office started for one never reads
//! a saved human session, even on the human's own account.
mod console;
mod flow;
mod store;

use crate::{Action, Failure, Origin, Result, SessionRequest, base_url, chat_failure, report};
use flow::Refusal;
use serde_json::{Value, json};
use std::{env, process::ExitCode};
use store::Store;

pub(crate) const EXPIRED: Failure = (
    "session_expired",
    "The Office no longer accepts the saved session. Run reverie login",
);

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Login,
    Logout,
}

impl Command {
    pub(crate) fn of(action: &Action) -> Option<Self> {
        match action {
            Action::Login => Some(Self::Login),
            Action::Logout => Some(Self::Logout),
            _ => None,
        }
    }
}

pub(crate) struct Options {
    pub(crate) json: bool,
    /// Whether `--session-stdin` was given.
    pub(crate) piped: bool,
}

pub(crate) fn laptop_selected() -> bool {
    env::var_os("REVERIE_WORKER_IDENTITY_FILE").is_some()
}

/// Whether this process belongs to an employee session rather than a person.
fn employee_process() -> bool {
    laptop_selected() || env::var_os("REVERIE_SESSION_ID").is_some()
}

/// The saved human session an ordinary command should present, if any.
pub(crate) fn saved(piped: bool, origin: Origin<'_>) -> Result<Option<String>> {
    let host = matches!(origin, Origin::Host) && !employee_process();
    select(piped, host, || {
        let configured = env::var("REVERIE_API_URL").unwrap_or_default();
        // An invalid address is reported by the command itself.
        match (base_url(&configured, false), Store::for_user()) {
            (Ok(base), Some(sessions)) => sessions.load(&store::key(base)?),
            _ => Ok(None),
        }
    })
}

/// A piped session takes precedence, and only a person on the host has a saved one.
fn select(
    piped: bool,
    host: bool,
    load: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<String>> {
    if piped || !host {
        return Ok(None);
    }
    load()
}

/// The Office address and the place its session is kept.
struct Target {
    base: String,
    key: String,
    store: Store,
}

impl Target {
    fn resolve(options: &Options, origin: Origin<'_>) -> std::result::Result<Self, Refusal> {
        if options.piped {
            return Err(Refusal::new(
                "usage",
                "login and logout manage the saved session. Omit --session-stdin",
                2,
            ));
        }
        if !matches!(origin, Origin::Host) || employee_process() {
            return Err(Refusal::new(
                "human_required",
                "An employee session uses its own identity. Sign in from your own terminal",
                3,
            ));
        }
        let configured = env::var("REVERIE_API_URL").unwrap_or_default();
        let base = base_url(&configured, false)?.to_owned();
        let key = store::key(&base)?;
        let store = Store::for_user().ok_or_else(|| {
            Refusal::new(
                "session_store",
                "Set HOME or XDG_STATE_HOME so the session can be kept",
                4,
            )
        })?;
        Ok(Self { base, key, store })
    }
}

type Outcome = std::result::Result<(Value, String), Refusal>;

fn unkept((code, message): Failure) -> Refusal {
    Refusal::new(code, message, 4)
}

/// Run `login` or `logout` and report the outcome.
pub(crate) fn command(
    action: Command,
    options: Options,
    origin: Origin<'_>,
    session: Option<SessionRequest>,
) -> ExitCode {
    let outcome = Target::resolve(&options, origin).and_then(|target| {
        let mut send = session.ok_or_else(|| {
            Refusal::new("unavailable", "Sign-in is unavailable in this client", 4)
        })?;
        match action {
            Command::Login => login(&target, &mut console::Terminal::open(), &mut send),
            Command::Logout => logout(&target, &mut send),
        }
    });
    match outcome {
        Ok((data, text)) => report(Ok((data.to_string(), text)), options.json, false),
        Err(refusal) => chat_failure(options.json, refusal.code, &refusal.message, refusal.status),
    }
}

fn login(
    target: &Target,
    console: &mut dyn console::Console,
    send: &mut flow::Transport<'_>,
) -> Outcome {
    target.store.prepare().map_err(unkept)?;
    let replaced = target.store.load(&target.key).ok().flatten();
    let session = flow::sign_in(&target.base, console, send)?;
    if let Err(failure) = target.store.save(&target.key, &session) {
        // Never leave a live session that no command can use or end.
        let _ = flow::sign_out(&target.base, &session, send);
        return Err(unkept(failure));
    }
    if let Some(replaced) = replaced.filter(|replaced| *replaced != session) {
        // The earlier session has no file now, so end it instead of letting it linger.
        let _ = flow::sign_out(&target.base, &replaced, send);
    }
    Ok((
        json!({ "signedIn": true, "server": target.key }),
        format!(
            "Signed in to {}. The session is kept in {}",
            target.key,
            target.store.path(&target.key).display()
        ),
    ))
}

fn logout(target: &Target, send: &mut flow::Transport<'_>) -> Outcome {
    let saved = target.store.load(&target.key);
    let removed = target.store.forget(&target.key).map_err(unkept)?;
    let done = |text: String| Ok((json!({ "signedOut": true, "server": target.key }), text));
    match saved {
        Ok(Some(session)) => match flow::sign_out(&target.base, &session, send) {
            Ok(()) => done(format!("Signed out of {}", target.key)),
            Err(refusal) => Err(Refusal {
                message: format!(
                    "The saved session was deleted, but the Office did not confirm the sign-out. {}",
                    refusal.message
                ),
                ..refusal
            }),
        },
        Ok(None) if !removed => done(format!("No saved session for {}", target.key)),
        // A file this command could not trust was never sent to the Office.
        _ => done(format!(
            "Deleted the unreadable saved session for {}. Its Office session ends when it expires",
            target.key
        )),
    }
}

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod tests;
