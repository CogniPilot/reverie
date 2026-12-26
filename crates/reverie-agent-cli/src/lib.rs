//! `reverie agent ...`: the commands an employee runs in its laptop, and an agent in a session of
//! the console image. Each is a thin client of office routes that already exist: the office
//! authenticates the caller and checks its grants, and no command decides either.
//!
//! A command lives here as a function that returns an exit code and prints through `Io`, so the
//! whole surface is tested against a fixture of the office.
mod api;
mod capabilities;
mod commands;
mod context;
mod credentials;
mod employee;
#[cfg(test)]
mod fixture;
mod github;
mod json;
mod self_context;
mod transport;
mod ui;

use api::Failed;
use clap::{CommandFactory, Parser, Subcommand, error::ErrorKind};
pub use context::Environment;
use std::{
    ffi::OsString,
    process::ExitCode,
    time::{Duration, Instant},
};
use ui::{Console, Deps, FAIL, Io, Paint, exit};

#[derive(Parser)]
#[command(
    name = "reverie agent",
    bin_name = "reverie agent",
    about = "Commands of the agent in this session that run in the native client",
    disable_help_subcommand = true
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Read current self profile/core context; old startup is unknown without a harness receipt
    #[command(args_conflicts_with_subcommands = true)]
    Context {
        /// Machine-readable current context and capture availability
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        member: Option<ContextMember>,
    },
    /// Read current authenticated grants, supported commands and credential references; writes nothing
    Capabilities {
        /// Machine-readable current capability report
        #[arg(long)]
        json: bool,
    },
    /// Read issue, comments (first 100), or job-log from GitHub as JSON
    Github {
        kind: String,
        repo: String,
        number: String,
        /// Use a named owner-granted credential for this repository. Default is anonymous.
        #[arg(long, value_name = "name")]
        credential: Option<String>,
    },
    /// List granted named PATs or explicitly install one private local copy; never prints material
    #[command(subcommand)]
    Credentials(Credentials),
    /// Explicitly enter or leave office using your owner-granted manageOffice permission; saved identity and conversations remain
    Office {
        #[arg(value_name = "employee-id")]
        employee: String,
        /// Enter office and request normal startup, including a deliberately stopped employee
        #[arg(long = "in")]
        enter: bool,
        /// Leave office and stop the employee through the normal attendance route
        #[arg(long = "out")]
        leave: bool,
        /// Print the real attendance/startup result; startup acknowledgement is not native readiness
        #[arg(long)]
        json: bool,
    },
    /// Request a same-recipe employee restart using manageOffice; never edits runtime, plan or account
    RestartEmployee {
        #[arg(value_name = "employee-id")]
        employee: String,
        /// Explicitly request stalled-agent recovery, confirmed against the current session; existing stop holds remain
        #[arg(long)]
        force: bool,
        /// Print the normal restart acknowledgement, not a claim of native readiness
        #[arg(long)]
        json: bool,
    },
    /// Read an employee’s Claude model, or choose one with your owner-granted manageModels permission; it is applied with /model only at an idle, empty composer
    Model {
        #[arg(value_name = "employee-id")]
        employee: String,
        model: Option<String>,
        /// Also set the effort: low, medium, high, xhigh or max
        #[arg(long, value_name = "level")]
        effort: Option<String>,
        /// Print the server’s model status: applied, pending (with why) or failed
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ContextMember {
    /// Report an exact previously issued context snapshot as harness input
    Receipt {
        /// Exact prior server-issued snapshot digest
        #[arg(long, value_name = "sha256")]
        digest: String,
        /// startup or model-request; harness-reported inclusion only
        #[arg(long, value_name = "stage")]
        stage: String,
        /// Machine-readable report metadata
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum Credentials {
    /// List current named publication credential grants without secret values
    List {
        /// Machine-readable granted credential metadata
        #[arg(long)]
        json: bool,
    },
    /// Inspect own registration/grant availability; expiry and repository access stay explicit unknowns
    Status {
        /// Machine-readable own credential availability without paths or material
        #[arg(long)]
        json: bool,
    },
    /// Install one granted credential as a private local file; never print its value
    Install {
        #[arg(value_name = "name-or-id")]
        reference: String,
        /// Machine-readable installation metadata; never token material
        #[arg(long)]
        json: bool,
    },
}

impl Command {
    /// Whether the command prints JSON.
    fn json(&self) -> bool {
        match self {
            Self::Capabilities { json }
            | Self::Office { json, .. }
            | Self::RestartEmployee { json, .. }
            | Self::Model { json, .. }
            | Self::Context {
                member: Some(ContextMember::Receipt { json, .. }),
                ..
            }
            | Self::Context { json, member: None } => *json,
            Self::Github { .. } => true,
            Self::Credentials(
                Credentials::List { json }
                | Credentials::Status { json }
                | Credentials::Install { json, .. },
            ) => *json,
        }
    }
}

#[cfg(test)]
fn paths_under(command: &clap::Command, prefix: &str, paths: &mut Vec<String>) {
    for child in command.get_subcommands() {
        let path = format!("{prefix} {}", child.get_name());
        paths_under(child, &path, paths);
        paths.push(path);
    }
}

/// Every command path this crate parses, parents included, sorted.
#[cfg(test)]
fn parsed_paths() -> Vec<String> {
    let mut paths = Vec::new();
    paths_under(&Args::command(), "agent", &mut paths);
    paths.sort();
    paths
}

/// Whether `reverie <args>` is a command of this crate. `agent` alone and its own help stay with
/// the client that lists every command.
pub fn owns(args: &[OsString]) -> bool {
    let [group, name, ..] = args else {
        return false;
    };
    let tree = Args::command();
    group == "agent"
        && name
            .to_str()
            .is_some_and(|name| tree.find_subcommand(name).is_some())
}

fn run(command: &Command, deps: &mut Deps<'_>) -> Result<u8, Failed> {
    match command {
        Command::Capabilities { .. } => capabilities::capabilities(deps),
        Command::Context { member: None, .. } => Ok(self_context::context(deps)),
        Command::Context {
            member: Some(ContextMember::Receipt { digest, stage, .. }),
            ..
        } => Ok(self_context::context_receipt(deps, digest, stage)),
        Command::Office {
            employee,
            enter,
            leave,
            ..
        } => Ok(match (enter, leave) {
            (true, false) => employee::office(deps, employee, employee::Action::In),
            (false, true) => employee::office(deps, employee, employee::Action::Out),
            _ => deps.fail("Choose exactly one of --in or --out.", exit::REFUSED),
        }),
        Command::RestartEmployee {
            employee, force, ..
        } => Ok(employee::office(
            deps,
            employee,
            employee::Action::Restart { force: *force },
        )),
        Command::Model {
            employee,
            model,
            effort,
            ..
        } => employee::model(deps, employee, model.as_deref(), effort.as_deref()),
        Command::Github {
            kind,
            repo,
            number,
            credential,
        } => {
            let mut web = transport::LiveWeb::within(Duration::from_secs(20));
            Ok(github::github(
                deps,
                &mut web,
                [kind, repo, number],
                credential.as_deref(),
            ))
        }
        Command::Credentials(Credentials::List { .. }) => Ok(credentials::list(deps)),
        Command::Credentials(Credentials::Status { .. }) => Ok(credentials::status(deps)),
        Command::Credentials(Credentials::Install { reference, .. }) => {
            Ok(credentials::install(deps, reference))
        }
    }
}

/// What the Node client says wherever a command is missing: the route form, and how to call it.
const ROUTE_HINT: &str = "Every reverie agent command calls one office route, and the office's own sentences name it (an escalation brief names each step's route). Call that route with `reverie agent api <METHOD> <route> [--data '<json>']`, for example `reverie agent api POST /api/company/escalations/<id>/rebuild`.";

/// The first word that names no member of the group it was given to, with the groups before it.
fn unknown_member(args: &[OsString]) -> Option<String> {
    let mut command = Args::command();
    let mut path = vec!["agent".to_owned()];
    for word in args {
        let word = word.to_str()?;
        if word.starts_with('-') || !command.has_subcommands() {
            return None;
        }
        path.push(word.to_owned());
        match command.find_subcommand(word).cloned() {
            Some(member) => command = member,
            None => return Some(path.join(" ")),
        }
    }
    None
}

/// Run `reverie agent <args>` with the live office and return the process status.
pub fn entry(args: impl IntoIterator<Item = OsString>, env: &Environment) -> ExitCode {
    let args: Vec<OsString> = args.into_iter().collect();
    let name = std::iter::once(OsString::from("reverie agent"));
    let parsed = match Args::try_parse_from(name.chain(args.iter().cloned())) {
        Ok(parsed) => parsed,
        Err(error) => {
            if let Some(path) = unknown_member(&args) {
                eprintln!(
                    "This reverie client has no command '{path}'; it may be older than the office. {ROUTE_HINT}"
                );
                return ExitCode::from(exit::REFUSED);
            }
            let _ = error.print();
            let shown = matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            );
            return ExitCode::from(if shown { exit::OK } else { exit::ERROR });
        }
    };
    let paint = Paint::detect(env);
    let mut io = Console;
    let identity = || {
        reverie_office_cli::selected_worker_identity()
            .ok()
            .flatten()
    };
    let context = match context::resolve(env, identity, || context::data_env_file(env)) {
        Ok(context) => context,
        Err(context::Refusal::Guard(message)) => {
            io.err(&paint.err(&format!("{FAIL} {message}")));
            return ExitCode::from(exit::REFUSED);
        }
        Err(context::Refusal::Credential) => {
            io.err(&paint.err(&format!("{FAIL} Docker worker credential unavailable")));
            return ExitCode::from(exit::ERROR);
        }
    };
    let mut api = transport::Reconnecting {
        inner: transport::Http,
        sleep: &mut std::thread::sleep,
        now: &mut Instant::now,
        notice: &mut |line| Console.err(line),
    };
    let mut deps = Deps {
        context: &context,
        api: &mut api,
        io: &mut io,
        json: parsed.command.json(),
        paint,
        env,
    };
    let status = run(&parsed.command, &mut deps).unwrap_or_else(|Failed(message)| {
        Console.err(&paint.err(&format!("{FAIL} {message}")));
        exit::ERROR
    });
    ExitCode::from(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_listed_native_paths_are_exactly_the_parsed_tree() {
        assert_eq!(commands::native(), parsed_paths());
    }

    #[test]
    fn owns_only_its_own_commands() {
        for (args, expected) in [
            (&["agent", "credentials", "list", "--json"][..], true),
            (&["agent", "credentials"][..], true),
            (&["agent", "capabilities"][..], true),
            (&["agent", "github", "issue", "owner/repo", "1"][..], true),
            (&["agent"][..], false),
            (&["agent", "--help"][..], false),
            (&["agent", "chat", "say", "hello"][..], false),
            (&["credentials", "list"][..], false),
            (&["board", "show"][..], false),
        ] {
            assert_eq!(owns(&words(args)), expected, "{args:?}");
        }
    }

    #[test]
    fn names_a_member_no_group_has() {
        for (args, expected) in [
            (
                &["credentials", "absent"][..],
                Some("agent credentials absent"),
            ),
            (
                &["credentials", "absent", "--json"][..],
                Some("agent credentials absent"),
            ),
            (&["credentials", "list", "extra"][..], None),
            (&["credentials", "--json", "absent"][..], None),
            (&["credentials"][..], None),
            (&["capabilities", "extra"][..], None),
            (&["github", "issue"][..], None),
        ] {
            assert_eq!(
                unknown_member(&words(args)).as_deref(),
                expected,
                "{args:?}"
            );
        }
    }

    #[test]
    fn keeps_each_command_flag_set() {
        let parse =
            |args: &[&str]| Args::try_parse_from(std::iter::once(&"reverie agent").chain(args));
        assert!(parse(&["credentials", "install", "repo-code", "--json"]).is_ok());
        assert!(parse(&["credentials", "install"]).is_err());
        // No destination, actor or print-material flag exists.
        for flag in ["--home", "--output", "--employee", "--print", "--token"] {
            assert!(
                parse(&["credentials", "install", "repo-code", flag]).is_err(),
                "{flag}"
            );
            assert!(parse(&["credentials", "list", flag]).is_err(), "{flag}");
        }
        assert!(
            parse(&[
                "github",
                "issue",
                "owner/repo",
                "7",
                "--credential",
                "repo-code"
            ])
            .is_ok()
        );
        assert!(parse(&["github", "issue", "owner/repo"]).is_err());
        assert!(parse(&["capabilities", "--json"]).is_ok());
        assert!(parse(&["capabilities", "extra"]).is_err());
    }
}
