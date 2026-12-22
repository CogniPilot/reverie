use super::{MAX_BYTES, decode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Outcome {
    Usable { tmux: String },
    NoTools { why: &'static str },
    Unknown { why: &'static str },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    version: u8,
    purpose: String,
    presence: Presence,
    tmux: Tmux,
}

#[derive(Deserialize)]
struct Presence {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    status: Option<i64>,
    output: String,
    failed: bool,
}

#[derive(Deserialize)]
struct Tmux {
    #[serde(flatten)]
    read: Presence,
    missing: bool,
}

/// Only an exact tools refusal permanently refutes an image.
pub fn classify(output: &str) -> Outcome {
    let Some(report) = read(output) else {
        return Outcome::Unknown {
            why: "the check printed no report",
        };
    };
    if report.presence.output == "NO-TOOLS\n" {
        return Outcome::NoTools {
            why: "it has no tmux under /opt/reverie-worker-tools (the worker tools were not built in)",
        };
    }
    if report.tmux.missing {
        return Outcome::NoTools {
            why: "its tmux under /opt/reverie-worker-tools cannot be executed",
        };
    }
    if report.presence.status == Some(0)
        && !report.presence.failed
        && report.presence.output == "ABSENT\n"
        && report.tmux.read.status == Some(0)
        && !report.tmux.read.failed
        && let Some(tmux) = version(&report.tmux.read.output)
    {
        return Outcome::Usable {
            tmux: tmux.to_owned(),
        };
    }
    let why = if report.presence.output == "ABSENT\n" && report.presence.status == Some(0) {
        "its tmux did not give its version"
    } else {
        "the read the office makes in a laptop did not answer in a container of it"
    };
    Outcome::Unknown { why }
}

fn version(wire: &str) -> Option<&str> {
    let version = wire.strip_suffix('\n').unwrap_or(wire);
    let token = version.strip_prefix("tmux ")?;
    (!token.chars().any(char::is_whitespace) && (1..=64).contains(&token.encode_utf16().count()))
        .then_some(version)
}

fn read(output: &str) -> Option<Report> {
    if output.len() > MAX_BYTES {
        return None;
    }
    let line = output
        .rsplit('\n')
        .find(|line| line.trim_start().starts_with('{'))?;
    let report: Report = decode(line)?;
    (report.version == 1
        && report.purpose == "reverie-worker-tools-probe-v1"
        && report.presence.output.encode_utf16().count() <= 256
        && report.tmux.read.output.encode_utf16().count() <= 256)
        .then_some(report)
}
