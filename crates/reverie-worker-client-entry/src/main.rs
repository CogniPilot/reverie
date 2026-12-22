//! Static fixed client entry: sanitize before a dynamic loader or Node can run.
#![forbid(unsafe_code)]
use reverie_office_cli::{MANAGED_CLAUDE_BRIEF, boxed_claude_settings};
use std::{
    ffi::OsString,
    io::{self, Write},
    os::unix::process::CommandExt,
    process::{Command, ExitCode},
};
mod bounded_process;
mod client_qualification;
mod install;
mod office;
#[cfg(target_os = "linux")]
mod plan_install;
#[cfg(target_os = "linux")]
mod plan_protocol;
use reverie_worker_client_manifest::NODE;
const SCRIPT: &str = "/opt/reverie-worker-client/bin/reverie.mjs";
const KEYS: &[&str] = &[
    "HOME",
    "TERM",
    "REVERIE_MUX",
    "REVERIE_SESSION_ID",
    "REVERIE_API_URL",
    "REVERIE_WORKER_IDENTITY_FILE",
    "REVERIE_HOOK_GENERATION",
];
fn readonly_role(args: &[OsString]) -> bool {
    matches!(args, [help] if matches!(help.to_str(), Some("--help" | "-h")))
}
/// What every client command starts with, whatever its caller exported.
const FIXED: [(&str, &str); 3] = [
    ("PATH", "/bin:/usr/bin"),
    ("LANG", "C.UTF-8"),
    ("LC_ALL", "C.UTF-8"),
];
/// The worker API context of the caller's environment, and nothing else of it.
fn selected(
    args: &[OsString],
    environment: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<Vec<(OsString, OsString)>, &'static str> {
    let selected = environment
        .into_iter()
        .filter(|(key, _)| key.to_str().is_some_and(|key| KEYS.contains(&key)))
        .collect::<Vec<_>>();
    if !readonly_role(args)
        && !selected
            .iter()
            .any(|(key, value)| key == "REVERIE_WORKER_IDENTITY_FILE" && !value.is_empty())
    {
        return Err("a private bound worker credential file is required");
    }
    Ok(selected)
}
fn command(
    args: &[OsString],
    environment: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<Command, &'static str> {
    let selected = selected(args, environment)?;
    let mut command = Command::new(NODE);
    command.env_clear().envs(FIXED);
    // Native addons stay enabled: the bundled client shares office code that calls the office module, and loads
    // only the capsule's own read-only copy of it (apps/web/src/owner-auth/native-module.ts). Disabling addons
    // protected nothing here: the agent that runs this client already runs any code it likes as the same user.
    command
        .envs(selected)
        .args(["--no-global-search-paths", SCRIPT])
        .args(args);
    Ok(command)
}
fn main() -> std::process::ExitCode {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if let Some(result) = client_qualification::arguments(&args) {
        return match result.and_then(client_qualification::run) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => {
                eprintln!("Worker client qualification refused");
                ExitCode::FAILURE
            }
        };
    }
    if hook_settings(&args) {
        let mut output = io::stdout().lock();
        return match serde_json::to_writer(&mut output, &boxed_claude_settings()) {
            Ok(()) if writeln!(output).is_ok() => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    if session_brief(&args) {
        // Read the hook input before running the installed brief. Its contents
        // carry no caller identity or instructions for the Office.
        if install::read_bounded(
            reverie_office_cli::BOXED_CALLBACK_BYTES,
            std::time::Duration::from_secs(2),
        )
        .is_err()
        {
            return ExitCode::FAILURE;
        }
        return office::session_brief();
    }
    if managed_claude_brief() && args == brief_arguments() {
        // A workspace may still have the general SessionStart wrapper.
        return ExitCode::SUCCESS;
    }
    if let [role] = args.as_slice() {
        match role.to_str() {
            Some("--office-chat-read-protocol") => {
                return reverie_office_cli::chat::protocol_entry();
            }
            Some("--office-chat-pins-protocol") => {
                return reverie_office_cli::chat::pins_protocol_entry();
            }
            Some("--office-chat-notice-protocol") => {
                return reverie_office_cli::chat::notice::protocol_entry();
            }
            Some("--office-board-write-protocol") => {
                return reverie_office_cli::board_write_protocol();
            }
            Some("--office-journal-brief-protocol") => {
                return reverie_office_cli::journal_brief_protocol();
            }
            _ => {}
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(status) = plan_command(&args) {
        return status;
    }
    if let Some(result) = install::arguments(&args) {
        return match result.and_then(install::run) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("worker credential install refused or unconfirmed: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if let Some(status) = office::commands(&args) {
        return status;
    }
    if reverie_agent_cli::owns(&args) {
        return agent(&args, std::env::vars_os());
    }
    let error = match command(&args, std::env::vars_os()) {
        Ok(mut command) => command.exec().to_string(),
        Err(message) => message.to_owned(),
    };
    eprintln!("worker client refused: {error}");
    std::process::ExitCode::FAILURE
}

/// Run a command of the native agent client with what the Node client would have been given.
fn agent(
    args: &[OsString],
    environment: impl IntoIterator<Item = (OsString, OsString)>,
) -> ExitCode {
    match agent_environment(args, environment) {
        Ok(environment) => reverie_agent_cli::entry(args[1..].iter().cloned(), &environment),
        Err(message) => {
            eprintln!("worker client refused: {message}");
            ExitCode::FAILURE
        }
    }
}

fn agent_environment(
    args: &[OsString],
    environment: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<reverie_agent_cli::Environment, &'static str> {
    let fixed = FIXED.map(|(key, value)| (OsString::from(key), OsString::from(value)));
    Ok(reverie_agent_cli::Environment::new(
        fixed.into_iter().chain(selected(args, environment)?),
    ))
}

#[cfg(target_os = "linux")]
fn plan_command(args: &[OsString]) -> Option<ExitCode> {
    if let Some(result) = plan_protocol::arguments(args) {
        return Some(match result.and_then(plan_protocol::run) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("worker plan protocol unavailable: {error}");
                std::process::ExitCode::FAILURE
            }
        });
    }
    if let Some(result) = plan_install::account_status::arguments(args) {
        return Some(match result.and_then(plan_install::account_status::run) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => {
                eprintln!("Native selected account status unconfirmed");
                ExitCode::FAILURE
            }
        });
    }
    if let Some(result) = plan_install::source_read::arguments(args) {
        return Some(match result.and_then(plan_install::source_read::run) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Source metadata refused: {}", error.phase());
                ExitCode::FAILURE
            }
        });
    }
    if let Some(result) = plan_install::arguments(args) {
        return Some(match result.and_then(plan_install::run) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("worker plan generation refused or unconfirmed: {error}");
                std::process::ExitCode::FAILURE
            }
        });
    }
    None
}

fn hook_settings(args: &[OsString]) -> bool {
    matches!(args, [group, role] if group == "worker-client" && role == "hook-settings")
}

fn session_brief(args: &[OsString]) -> bool {
    matches!(args, [group, role] if group == "worker-callback" && role == "session-brief")
}

fn brief_arguments() -> Vec<OsString> {
    ["agent", "journal", "brief", "--hook-event", "SessionStart"]
        .into_iter()
        .map(OsString::from)
        .collect()
}

fn managed_claude_brief() -> bool {
    std::env::var_os(MANAGED_CLAUDE_BRIEF).as_deref() == Some(std::ffi::OsStr::new("1"))
        && std::env::var_os("REVERIE_WORKER_IDENTITY_FILE").is_some_and(|value| !value.is_empty())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }
    #[test]
    fn only_exact_readonly_roles_work_without_a_credential() {
        assert!(command(&args(&["--help"]), []).is_ok());
        assert!(hook_settings(&args(&["worker-client", "hook-settings"])));
        assert!(session_brief(&args(&["worker-callback", "session-brief"])));
        assert!(matches!(
            client_qualification::arguments(&args(&[
                "worker-client",
                "status",
                "--expected-digest",
                &"a".repeat(64)
            ])),
            Some(Ok(_))
        ));
        for values in [
            &["agent", "ls"][..],
            &["--", "agent", "ls"],
            &["worker-client", "hook-settings", "agent"],
            &["worker-callback", "session-brief", "--json"],
        ] {
            assert!(command(&args(values), []).is_err());
            assert!(!hook_settings(&args(values)));
            assert!(!session_brief(&args(values)));
        }
    }
    #[test]
    fn empty_environment_blocks_autoload_and_never_uses_a_selected_program_or_path() {
        let environment = [
            ("LD_PRELOAD", "/evil.so"),
            ("LD_AUDIT", "/evil.so"),
            ("NODE_OPTIONS", "--require=/evil.cjs"),
            ("NODE_COMPILE_CACHE", "/evil"),
            ("NODE_PATH", "/evil"),
            ("PATH", "/evil"),
            ("REVERIE_PASSWORD", "forbidden"),
            ("REVERIE_WORKER_SOCKET", "/evil"),
            (
                "REVERIE_WORKER_IDENTITY_FILE",
                "/home/agent/private/identity",
            ),
            ("REVERIE_SESSION_ID", "actual-session"),
        ]
        .into_iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)));
        let command = command(&args(&["agent", "ls"]), environment).unwrap();
        assert_eq!(command.get_program(), OsStr::new(NODE));
        let selected = command
            .get_envs()
            .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value.to_owned())))
            .collect::<Vec<_>>();
        for blocked in [
            "LD_PRELOAD",
            "LD_AUDIT",
            "NODE_OPTIONS",
            "NODE_COMPILE_CACHE",
            "NODE_PATH",
            "REVERIE_PASSWORD",
            "REVERIE_WORKER_SOCKET",
        ] {
            assert!(!selected.iter().any(|(key, _)| key == blocked));
        }
        assert!(
            selected
                .iter()
                .any(|(key, value)| key == "PATH" && value == "/bin:/usr/bin")
        );
        assert_eq!(
            command.get_args().take(2).collect::<Vec<_>>(),
            [OsStr::new("--no-global-search-paths"), OsStr::new(SCRIPT)]
        );
    }
    #[test]
    fn a_native_agent_command_is_given_what_the_node_client_was() {
        let native = args(&["agent", "credentials", "install", "repo-code", "--json"]);
        assert!(reverie_agent_cli::owns(&native));
        assert!(reverie_agent_cli::owns(&args(&["agent", "capabilities"])));
        for other in [
            &["agent", "ls"][..],
            &["agent"],
            &["credentials", "list"],
            &["--help"],
        ] {
            assert!(!reverie_agent_cli::owns(&args(other)), "{other:?}");
        }
        assert_eq!(
            agent_environment(&native, []).err(),
            Some("a private bound worker credential file is required")
        );
        let environment = [
            ("LD_PRELOAD", "/evil.so"),
            ("PATH", "/evil"),
            ("REVERIE_PASSWORD", "forbidden"),
            ("REVERIE_AGENT_HOME", "/elsewhere"),
            (
                "REVERIE_WORKER_IDENTITY_FILE",
                "/home/agent/private/identity",
            ),
            ("REVERIE_SESSION_ID", "actual-session"),
            ("HOME", "/home/agent"),
        ]
        .into_iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)));
        let given = format!("{:?}", agent_environment(&native, environment).unwrap());
        for kept in [
            "/bin:/usr/bin",
            "C.UTF-8",
            "actual-session",
            "/home/agent/private/identity",
        ] {
            assert!(given.contains(kept), "{kept} in {given}");
        }
        for blocked in ["evil", "forbidden", "elsewhere"] {
            assert!(!given.contains(blocked), "{blocked} in {given}");
        }
    }
}
