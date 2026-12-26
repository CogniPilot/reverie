//! Fixed tmux commands that change one Office session or the Office server.
//!
//! Each is one tmux client with fixed words around checked values. A session is always
//! named exactly (`=NAME`), never by the prefix match tmux gives a bare name, and no
//! command here starts a server.
use super::{DIAGNOSTIC_BYTES, LIMIT_BYTES, run};
use crate::tmux_client::escape_tmux_separator;
use reverie_core::terminal_reconcile::local_name_fragment;

/// The pane report of one session: id, index, process id, width and height of each pane.
pub const SESSION_PANES_FORMAT: &str =
    "#{pane_id}:#{pane_index}:#{pane_pid}:#{pane_width}:#{pane_height}";

/// One change of a session, or of the server for [`SessionEffect::TrueColor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEffect<'a> {
    /// Set a variable in the session's environment, or remove it when `value` is `None`.
    /// The value never appears on a pane's command line.
    SetEnvironment {
        name: &'a str,
        key: &'a str,
        value: Option<&'a str>,
    },
    /// Turn the status line off: the website shows what it showed.
    HideStatus {
        name: &'a str,
    },
    /// Pass 24-bit colour through, for every session of the server.
    TrueColor,
    Mouse {
        name: &'a str,
        on: bool,
    },
    Kill {
        name: &'a str,
    },
}

impl SessionEffect<'_> {
    /// The words after the socket, or `None` for a name, key or value tmux is not given.
    pub fn arguments(&self) -> Option<Vec<String>> {
        let words: Vec<&str> = match *self {
            Self::SetEnvironment { name, key, value } => {
                let mut args = environment_arguments(name, key, value)?;
                if value.is_some() {
                    let last = args.last_mut()?;
                    *last = escape_tmux_separator(std::mem::take(last));
                }
                return Some(args);
            }
            Self::HideStatus { name } => {
                return Some(owned(&[
                    "set-option",
                    "-t",
                    &active(name)?,
                    "status",
                    "off",
                ]));
            }
            Self::TrueColor => vec!["set-option", "-sa", "terminal-overrides", ",*:Tc"],
            Self::Mouse { name, on } => {
                let state = if on { "on" } else { "off" };
                return Some(owned(&["set-option", "-t", &active(name)?, "mouse", state]));
            }
            Self::Kill { name } => return Some(owned(&["kill-session", "-t", &session(name)?])),
        };
        Some(owned(&words))
    }
}

/// Literal words for a source-file command. The argv transport escapes a trailing
/// semicolon separately because tmux treats it as a separator in that transport.
pub(crate) fn environment_arguments(
    name: &str,
    key: &str,
    value: Option<&str>,
) -> Option<Vec<String>> {
    let target = session(name)?;
    if !environment_key(key) || value.is_some_and(|value| value.contains('\0')) {
        return None;
    }
    Some(match value {
        Some(value) => owned(&["setenv", "-t", &target, key, value]),
        None => owned(&["setenv", "-t", &target, "-u", key]),
    })
}

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// The session named exactly.
fn session(name: &str) -> Option<String> {
    local_name_fragment(name).map(|_| format!("={name}"))
}

/// The active pane of the session named exactly.
fn active(name: &str) -> Option<String> {
    session(name).map(|target| target + ":")
}

/// The names the console sets: capitals, digits and underscores, not starting with a digit.
fn environment_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Apply one change and say whether tmux carried it out.
pub async fn apply(socket: &str, effect: SessionEffect<'_>) -> bool {
    let Some(arguments) = effect.arguments() else {
        return false;
    };
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    run(socket, &words, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES)
        .await
        .is_ok_and(|output| output.status.success())
}

/// Every pane of one session as [`SESSION_PANES_FORMAT`] lines. `None` when tmux did not
/// answer or has no such session.
pub async fn session_panes(socket: &str, name: &str) -> Option<String> {
    let target = active(name)?;
    let output = run(
        socket,
        &["list-panes", "-t", &target, "-F", SESSION_PANES_FORMAT],
        LIMIT_BYTES,
        DIAGNOSTIC_BYTES,
    )
    .await
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::SessionEffect;

    fn words(effect: SessionEffect<'_>) -> Option<String> {
        effect.arguments().map(|arguments| arguments.join(" "))
    }

    /// The commands the console's manager ran for the same changes, word for word, except
    /// that a session is now named exactly.
    #[test]
    fn each_change_is_the_command_the_console_ran_with_an_exact_session_name() {
        let name = "reverie-0a1b2c3d";
        for (effect, command) in [
            (
                SessionEffect::SetEnvironment {
                    name,
                    key: "OPENAI_API_KEY",
                    value: Some("a value' with $(words)"),
                },
                "setenv -t =reverie-0a1b2c3d OPENAI_API_KEY a value' with $(words)",
            ),
            (
                SessionEffect::SetEnvironment {
                    name,
                    key: "CLAUDE_CODE_EFFORT_LEVEL",
                    value: None,
                },
                "setenv -t =reverie-0a1b2c3d -u CLAUDE_CODE_EFFORT_LEVEL",
            ),
            (
                SessionEffect::SetEnvironment {
                    name,
                    key: "KEY",
                    value: Some("ends in ;"),
                },
                r"setenv -t =reverie-0a1b2c3d KEY ends in \;",
            ),
            (
                SessionEffect::HideStatus { name },
                "set-option -t =reverie-0a1b2c3d: status off",
            ),
            (
                SessionEffect::TrueColor,
                "set-option -sa terminal-overrides ,*:Tc",
            ),
            (
                SessionEffect::Mouse { name, on: true },
                "set-option -t =reverie-0a1b2c3d: mouse on",
            ),
            (
                SessionEffect::Mouse { name, on: false },
                "set-option -t =reverie-0a1b2c3d: mouse off",
            ),
            (
                SessionEffect::Kill { name },
                "kill-session -t =reverie-0a1b2c3d",
            ),
        ] {
            assert_eq!(words(effect).as_deref(), Some(command));
        }
    }

    #[test]
    fn a_name_key_or_value_tmux_could_misread_gives_no_command() {
        let name = "reverie-0a1b2c3d";
        for effect in [
            SessionEffect::Kill { name: "other" },
            SessionEffect::Kill {
                name: "reverie-0a1b;kill-server",
            },
            SessionEffect::HideStatus { name: "" },
            SessionEffect::Mouse {
                name: "reverie-A",
                on: true,
            },
            SessionEffect::SetEnvironment {
                name,
                key: "-u",
                value: Some("x"),
            },
            SessionEffect::SetEnvironment {
                name,
                key: "lower",
                value: Some("x"),
            },
            SessionEffect::SetEnvironment {
                name,
                key: "9KEY",
                value: None,
            },
            SessionEffect::SetEnvironment {
                name,
                key: "KEY",
                value: Some("a\0b"),
            },
        ] {
            assert_eq!(words(effect), None, "{effect:?}");
        }
    }
}
