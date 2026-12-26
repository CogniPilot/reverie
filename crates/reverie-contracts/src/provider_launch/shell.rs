//! Scope tags carried by the tmux command of a native local shell launch.
use crate::{
    digest,
    docker_worker_credential::{hex32, uuid},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mark {
    attempt: String,
    previous_pid: Option<i32>,
    proof: [u8; 32],
}

impl Mark {
    pub fn new(attempt: &str, previous_pid: Option<i32>, proof: [u8; 32]) -> Option<Self> {
        (valid_attempt(attempt) && previous_pid.is_none_or(|pid| pid > 0)).then(|| Self {
            attempt: attempt.to_owned(),
            previous_pid,
            proof,
        })
    }

    pub fn parse(tag: &str) -> Option<Self> {
        let (attempt, rest) = tag.split_once(':')?;
        let (pid, proof) = rest.split_once(':')?;
        let previous_pid = if pid == "-" {
            None
        } else {
            let parsed: i32 = pid.parse().ok()?;
            (parsed.to_string() == pid).then_some(Some(parsed))?
        };
        Self::new(attempt, previous_pid, hex32(proof)?)
    }

    pub fn tag(&self) -> String {
        let pid = self
            .previous_pid
            .map_or_else(|| "-".to_owned(), |pid| pid.to_string());
        format!("{}:{pid}:{}", self.attempt, digest::hex(&self.proof))
    }

    pub fn previous_pid(&self) -> Option<i32> {
        self.previous_pid
    }
}

pub(super) fn valid_attempt(id: &str) -> bool {
    id != "00000000-0000-0000-0000-000000000000" && uuid(id)
}
