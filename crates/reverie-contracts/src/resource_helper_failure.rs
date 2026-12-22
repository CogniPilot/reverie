//! The closed diagnostic retained for an exited resource writer.
//! This observation never authorizes an effect or acknowledges a limit.
use regex_lite::Regex;
use std::sync::LazyLock;

const MAXIMUM_LINE_BYTES: usize = 8192;
const OUTCOME: &str = r"(?:; confirmed=[a-z]{1,16}(?:\.[a-z]{1,16}){1,3}(?:,[a-z]{1,16}(?:\.[a-z]{1,16}){1,3}){0,15})?; effectIssued=(?:true|false)\n\z";
const IO_PREFIX: &str = "BOXED_RESOURCE_IO";
const MISSING_PROCESS: &str =
    r"(?:No such process \(os error 3\)|No such file or directory \(os error 2\))";
const SUBJECT: &str =
    r"(?: \((?:box|(?:anchor|worker|member) [a-f0-9]{64}(?: task [1-9][0-9]{0,9})?)\))?";

static LOST_PROCESS: LazyLock<Regex> = LazyLock::new(|| {
    process_pattern(
        r"(?:/proc|/sys/fs/cgroup)(?:/[A-Za-z0-9._-]{1,255}){1,15}",
        OUTCOME,
    )
});
static PROBE_LOST_PROCESS: LazyLock<Regex> = LazyLock::new(|| {
    process_pattern(
        r"(?:/[A-Za-z0-9._-]{1,255}){1,16}",
        r"; effectIssued=false\n\z",
    )
});
static DEADLINE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^BOXED_RESOURCE_DEADLINE"));
static REFUSED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^BOXED_(?:RESOURCE|STORAGE)_[A-Z]{1,24}(?:_[A-Z]{1,24}){0,7}"));

fn pattern(prefix: &str) -> Regex {
    Regex::new(&format!("{prefix}{OUTCOME}")).expect("fixed resource helper diagnostic")
}

fn process_pattern(path: &str, suffix: &str) -> Regex {
    Regex::new(&format!(
        r"^(?:{IO_PREFIX}: {MISSING_PROCESS}(?: at {path})?{SUBJECT}|BOXED_RESOURCE_PID_EXITED){suffix}"
    ))
    .expect("fixed lost process diagnostic")
}

/// Exact read-only helper invocation. Whether it actually lost a process
/// still requires successful observation of the CLI's complete exit and streams.
pub fn is_read_only_probe(arguments: &[String]) -> bool {
    let [verb, container, program, mode, ..] = arguments else {
        return false;
    };
    (10..=512).contains(&arguments.len())
        && verb == "exec"
        && crate::worker_pool::hex_id(container)
        && program == "/bin/reverie-docker-resources"
        && matches!(mode.as_str(), "probe-pool" | "probe-worker")
        && arguments.iter().all(|argument| {
            argument.encode_utf16().count() <= 4096 && !argument.contains(['\r', '\n', '\0'])
        })
}

pub fn read_probe_lost_process(stderr: &str) -> bool {
    PROBE_LOST_PROCESS.is_match(stderr)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceHelperFailure {
    Unknown,
    LostProcess,
    Deadline,
    CloseUnconfirmed,
    Refused,
}

impl ResourceHelperFailure {
    pub fn classify(stderr: &str) -> Self {
        if stderr.len() > MAXIMUM_LINE_BYTES {
            return Self::Unknown;
        }
        if stderr.contains("BOXED_RESOURCE_CLOSE_UNCONFIRMED") {
            return Self::CloseUnconfirmed;
        }
        if stderr
            .find('\n')
            .is_none_or(|offset| offset + 1 != stderr.len())
        {
            return Self::Unknown;
        }
        if LOST_PROCESS.is_match(stderr) {
            return Self::LostProcess;
        }
        if DEADLINE.is_match(stderr) {
            return Self::Deadline;
        }
        if !stderr.starts_with(IO_PREFIX) && REFUSED.is_match(stderr) {
            return Self::Refused;
        }
        Self::Unknown
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::LostProcess => "lost-process",
            Self::Deadline => "deadline",
            Self::CloseUnconfirmed => "close-unconfirmed",
            Self::Refused => "refused",
        }
    }
}

#[cfg(test)]
mod tests;
