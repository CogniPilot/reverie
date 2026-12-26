//! A lost observation can be retried. An actual refusal or uncertain effect
//! keeps its existing hold and requires the original recovery workflow.
use super::Phase;
use crate::chat_message::WHITESPACE_PATTERN;
use regex_lite::Regex;
use std::sync::LazyLock;

const ATTEMPTS: u32 = 6;
const BACKOFF_MS: u32 = 3000;

pub(super) fn read_retry_delay(phase: Phase, attempt: u32, error: Option<&str>) -> Option<u32> {
    (phase == Phase::RecoveryRequired
        && (1..=ATTEMPTS).contains(&attempt)
        && error.is_some_and(lost_read))
    .then(|| BACKOFF_MS * attempt)
}

fn lost_read(message: &str) -> bool {
    static EMPTY_ENGINE_READ: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"\ACommand failed: /bin/docker [^\n]* (?:exec [a-f0-9]{{64}} /bin/cat /proc/1/stat|container inspect [a-f0-9]{{64}})[{WHITESPACE_PATTERN}]*\z"
        )).expect("fixed failed Docker observation pattern")
    });
    matches!(
        message,
        "DOCKER_PLAN_SOURCE_UNCONFIRMED"
            | "DOCKER_RESOURCE_PROBE_DEADLINE"
            | "DOCKER_RESOURCE_OBSERVATION_CHANGED"
            | "Unexpected end of JSON input"
    ) || EMPTY_ENGINE_READ.is_match(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCKER: &str =
        "Command failed: /bin/docker --host unix:///run/reverie-engine/docker.sock";
    const ID: &str = "8e0fe66b0b7b7010380b3c325815b79800c886f0626574764774bef216290650";

    #[test]
    fn an_empty_native_read_uses_the_existing_bounded_backoff() {
        let held = Phase::RecoveryRequired;
        let inspect = format!("{DOCKER} container inspect {ID}\n");
        let read = format!("{DOCKER} exec {ID} /bin/cat /proc/1/stat\u{feff}\r\n");
        for error in [&inspect[..], &read[..], "DOCKER_RESOURCE_PROBE_DEADLINE"] {
            assert_eq!(read_retry_delay(held, 1, Some(error)), Some(3000));
            assert_eq!(read_retry_delay(held, 6, Some(error)), Some(18000));
            assert_eq!(read_retry_delay(held, 0, Some(error)), None);
            assert_eq!(read_retry_delay(held, 7, Some(error)), None);
            assert_eq!(read_retry_delay(Phase::Completed, 1, Some(error)), None);
        }
    }

    #[test]
    fn a_refusal_or_effect_failure_remains_held() {
        let held = Phase::RecoveryRequired;
        for error in [
            format!("{DOCKER} container inspect {ID}\nError: No such container: {ID}"),
            format!("{DOCKER} container rm {ID}\n"),
            format!("{DOCKER} container stop {ID}\n"),
            "BOXED_RESOURCE_FOREIGN_CHILD".into(),
            "DOCKER_RESOURCE_PROBE_DEADLINE\n".into(),
        ] {
            assert_eq!(read_retry_delay(held, 1, Some(&error)), None);
        }
        assert_eq!(read_retry_delay(held, 1, None), None);
    }
}
