//! Short-lived evidence of the original source. Application authority is
//! separately rechecked at each effect and journal boundary.
use super::{CommandRead, EngineSource, EngineSourceError, Failure, Observation};
use reverie_contracts::docker_worker_selection::{PlanSource, PlanSourceStamp};
use std::{future::Future, sync::Arc, time::Instant};

const PROOF_MS: f64 = 20_000.0;

pub enum ProofCheck {
    Current,
    Expired(f64),
    Refused,
}

pub fn proof_check(started: f64, now: f64) -> ProofCheck {
    let elapsed = now - started;
    if !elapsed.is_finite() || elapsed < 0.0 {
        return ProofCheck::Refused;
    }
    if elapsed > PROOF_MS {
        return ProofCheck::Expired(elapsed);
    }
    ProofCheck::Current
}

pub struct SourceCapture {
    target: EngineSource,
    publication: Arc<Publication>,
}

struct Publication {
    row: String,
    binding: String,
    stamp: PlanSourceStamp,
}

impl Publication {
    fn matches(&self, row: &str, binding: &str) -> bool {
        (row == self.row && binding == self.binding) || self.stamp.matches(row, binding)
    }
}

impl SourceCapture {
    pub fn new(row: String, binding: String, deployment: &str, box_id: String) -> Option<Self> {
        let original = PlanSource::parse(&row, &binding)?;
        let target = EngineSource::published(&original, deployment, &box_id)?;
        Some(Self {
            target,
            publication: Arc::new(Publication {
                row,
                binding,
                stamp: original.into_stamp(),
            }),
        })
    }

    pub fn matches(&self, row: &str, binding: &str) -> bool {
        self.publication.matches(row, binding)
    }

    pub async fn observe<E, F>(
        &self,
        force: bool,
        started: f64,
        read: impl Fn(CommandRead, Vec<String>) -> F,
    ) -> Result<ProtectedObservation, Failure<EngineSourceError<E>>>
    where
        F: Future<Output = Result<Option<String>, E>>,
    {
        let clock = Instant::now();
        let (observation, started) = fresh_observation(
            started,
            || started + clock.elapsed().as_secs_f64() * 1000.0,
            |retry| {
                let read = &read;
                self.target.observe(force, move |command, arguments| {
                    read_attempt(force, retry, command, arguments, read)
                })
            },
        )
        .await?;
        let revoked = matches!(observation, Observation::ProviderUnavailable);
        Ok(ProtectedObservation {
            observation,
            publication: self.publication.clone(),
            started,
            revoked,
        })
    }
}

async fn read_attempt<E, F>(
    force: bool,
    retry: bool,
    command: CommandRead,
    arguments: Vec<String>,
    read: impl FnOnce(CommandRead, Vec<String>) -> F,
) -> Result<Option<String>, E>
where
    F: Future<Output = Result<Option<String>, E>>,
{
    // A force already permits an unobserved provider. The retry still reads
    // both physical bookends and verifies the installed worker client.
    if force && retry && command == CommandRead::Provider {
        return Ok(None);
    }
    read(command, arguments).await
}

// A slow read can age its own evidence out before returning. Repeat the
// complete read once with fresh bookends. A failed identity or authority
// check is terminal and nothing in this path stops or launches a laptop.
async fn fresh_observation<E, F>(
    started: f64,
    now: impl Fn() -> f64,
    read: impl Fn(bool) -> F,
) -> Result<(Observation, f64), Failure<E>>
where
    F: Future<Output = Result<Observation, Failure<E>>>,
{
    let first = read(false).await?;
    let ended = now();
    match proof_check(started, ended) {
        ProofCheck::Current => Ok((first, started)),
        ProofCheck::Refused => Err(Failure::Refused),
        ProofCheck::Expired(_) if matches!(first, Observation::ProviderUnavailable) => {
            Ok((first, started))
        }
        ProofCheck::Expired(_) => {
            let second = read(true).await?;
            match proof_check(ended, now()) {
                ProofCheck::Current => Ok((second, ended)),
                _ => Err(Failure::Refused),
            }
        }
    }
}

pub struct ProtectedObservation {
    observation: Observation,
    publication: Arc<Publication>,
    started: f64,
    revoked: bool,
}

impl ProtectedObservation {
    pub fn observation(&self) -> &Observation {
        &self.observation
    }

    pub(crate) fn deadline(&self) -> f64 {
        self.started + PROOF_MS
    }

    pub fn check(&mut self, row: &str, binding: &str, now: f64) -> ProofCheck {
        if self.revoked {
            return ProofCheck::Refused;
        }
        let check = match proof_check(self.started, now) {
            ProofCheck::Current if !self.publication.matches(row, binding) => ProofCheck::Refused,
            current => current,
        };
        self.revoked = !matches!(check, ProofCheck::Current);
        check
    }

    pub fn revoke(&mut self) {
        self.revoked = true;
    }

    pub fn revoked(&self) -> bool {
        self.revoked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, future::ready};

    #[test]
    fn proof_rejects_clock_regression_and_expires_after_twenty_seconds() {
        assert!(matches!(proof_check(9.0, 20_009.0), ProofCheck::Current));
        assert!(matches!(
            proof_check(9.0, 20_010.0),
            ProofCheck::Expired(20_001.0)
        ));
        assert!(matches!(proof_check(9.0, 8.0), ProofCheck::Refused));
        assert!(matches!(proof_check(9.0, f64::NAN), ProofCheck::Refused));
    }

    #[tokio::test]
    async fn a_slow_source_read_only_uses_fresh_repeated_evidence() {
        let attempts = Cell::new(0);
        let (observation, started) = fresh_observation(
            0.0,
            || [50_007.0, 51_000.0][attempts.get() - 1],
            |retry| {
                let next = attempts.get() + 1;
                assert_eq!(retry, next == 2);
                attempts.set(next);
                ready(Ok::<_, Failure<()>>(Observation::Stopped {
                    terminal_state_digest: next.to_string(),
                }))
            },
        )
        .await
        .unwrap();
        assert_eq!(attempts.get(), 2);
        assert_eq!(started, 50_007.0);
        assert!(
            matches!(observation, Observation::Stopped { terminal_state_digest } if terminal_state_digest == "2")
        );
    }

    #[tokio::test]
    async fn persistent_deadlines_and_failed_source_checks_do_not_keep_retrying() {
        let attempts = Cell::new(0);
        let expired = fresh_observation(
            0.0,
            || f64::from(attempts.get()) * 23_020.0,
            |_| {
                attempts.set(attempts.get() + 1);
                ready(Ok::<_, Failure<()>>(Observation::Stopped {
                    terminal_state_digest: "original".into(),
                }))
            },
        )
        .await;
        assert!(matches!(expired, Err(Failure::Refused)));
        assert_eq!(attempts.get(), 2);

        let refused = fresh_observation(
            0.0,
            || unreachable!(),
            |_| {
                attempts.set(attempts.get() + 1);
                ready(Err(Failure::Effect("source changed")))
            },
        )
        .await;
        assert!(matches!(refused, Err(Failure::Effect("source changed"))));
        assert_eq!(attempts.get(), 3);
    }

    #[tokio::test]
    async fn only_forced_retries_skip_the_optional_provider_probe() {
        let read = |observed, _| ready(Ok::<_, ()>(Some(format!("{observed:?}"))));
        for (force, retry, command, expected) in [
            (false, true, CommandRead::Provider, true),
            (true, false, CommandRead::Provider, true),
            (true, true, CommandRead::Provider, false),
            (true, true, CommandRead::Inspect, true),
            (true, true, CommandRead::NativeInit, true),
            (true, true, CommandRead::WorkerClient, true),
        ] {
            let actual = read_attempt(force, retry, command, Vec::new(), read)
                .await
                .unwrap();
            assert_eq!(actual, expected.then_some(format!("{command:?}")));
        }
    }
}
