//! Fixed engine and guest evidence used to abandon a plan candidate.
use super::{BoxedProviderTarget, INSPECT};
use crate::{
    office_docker_command::PackagedDockerCommand,
    plan_candidate_release::{self, Candidate, Effect, Evidence, Outcome, ReleaseError},
};
use reverie_contracts::boxed_provider::{ENVIRONMENT, Observation, ProbeMode};

use std::future::Future;

const READ_MS: u32 = 3_000;
const STOP_MS: u32 = 24_000;

#[derive(Debug)]
pub enum CandidateDispatchError<E> {
    Admission(E),
    Engine,
    Changed,
}

/// Each dispatch passes through the Office's current owner and journal fence.
/// Only this adapter can supply a command, and all commands name the same
/// validated candidate captured from the journal.
pub async fn release_plan_candidate<E>(
    candidate: &Candidate,
    target: &BoxedProviderTarget,
    start: impl Fn(Vec<String>, u32, bool) -> Result<PackagedDockerCommand, E>,
) -> Result<Outcome, ReleaseError<CandidateDispatchError<E>>> {
    let start = &start;
    release_with(candidate, target, |arguments, timeout, stop| async move {
        run(start, arguments, timeout, stop).await
    })
    .await
}

async fn release_with<E, F>(
    candidate: &Candidate,
    target: &BoxedProviderTarget,
    query: impl Fn(Vec<String>, u32, bool) -> F,
) -> Result<Outcome, ReleaseError<CandidateDispatchError<E>>>
where
    F: Future<Output = Result<String, CandidateDispatchError<E>>>,
{
    if candidate.container.as_deref() != Some(target.container.as_str())
        || candidate.deployment != target.deployment
        || candidate.employee != target.employee
    {
        return Err(ReleaseError::Evidence);
    }
    plan_candidate_release::release(candidate, |effect| dispatch(target, &query, effect)).await
}

async fn dispatch<E, F>(
    target: &BoxedProviderTarget,
    query: &impl Fn(Vec<String>, u32, bool) -> F,
    effect: Effect,
) -> Result<Evidence, CandidateDispatchError<E>>
where
    F: Future<Output = Result<String, CandidateDispatchError<E>>>,
{
    match effect {
        Effect::Provider => {
            let kind = match observe(target, query).await? {
                Observation::Absent => "absent",
                Observation::Exited(_) => "exited",
                Observation::Live(_) => "live",
                Observation::NoTools => return Ok(Evidence::ProviderUnavailable),
            };
            Ok(Evidence::Provider {
                running: true,
                kind: Some(kind.to_owned()),
            })
        }
        Effect::CheckTools => Ok(Evidence::WithoutTools(matches!(
            observe(target, query).await?,
            Observation::NoTools
        ))),
        Effect::Stop(_) => {
            if matches!(observe(target, query).await?, Observation::Live(_)) {
                return Err(CandidateDispatchError::Changed);
            }
            engine(query, effect, STOP_MS, true).await
        }
        _ => engine(query, effect, READ_MS, false).await,
    }
}

async fn engine<E, F>(
    query: &impl Fn(Vec<String>, u32, bool) -> F,
    effect: Effect,
    timeout: u32,
    stop: bool,
) -> Result<Evidence, CandidateDispatchError<E>>
where
    F: Future<Output = Result<String, CandidateDispatchError<E>>>,
{
    let arguments = effect.arguments().ok_or(CandidateDispatchError::Engine)?;
    query(arguments, timeout, stop).await.map(Evidence::Engine)
}

async fn observe<E, F>(
    target: &BoxedProviderTarget,
    query: &impl Fn(Vec<String>, u32, bool) -> F,
) -> Result<Observation, CandidateDispatchError<E>>
where
    F: Future<Output = Result<String, CandidateDispatchError<E>>>,
{
    let inspect = [
        "container",
        "inspect",
        "--format",
        INSPECT,
        target.container.as_str(),
    ];
    let before = target
        .inspect(&query(owned(inspect), READ_MS, false).await?)
        .map_err(|_| CandidateDispatchError::Changed)?;
    let mut arguments = vec!["exec"];
    arguments.extend(ENVIRONMENT.iter().flat_map(|value| ["--env", value]));
    arguments.push(target.container.as_str());
    arguments.extend(target.probe.arguments(ProbeMode::Presence));
    let answer = query(owned(arguments), READ_MS, false).await?;
    let after = target
        .inspect(&query(owned(inspect), READ_MS, false).await?)
        .map_err(|_| CandidateDispatchError::Changed)?;
    if before != after {
        return Err(CandidateDispatchError::Changed);
    }
    Observation::decode(&answer, target.probe.hooks).map_err(|_| CandidateDispatchError::Engine)
}

fn owned<'a>(arguments: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    arguments.into_iter().map(str::to_owned).collect()
}

async fn run<E>(
    start: &impl Fn(Vec<String>, u32, bool) -> Result<PackagedDockerCommand, E>,
    arguments: Vec<String>,
    timeout: u32,
    stop: bool,
) -> Result<String, CandidateDispatchError<E>> {
    let command = start(arguments, timeout, stop).map_err(CandidateDispatchError::Admission)?;
    let result = command
        .finish()
        .await
        .map_err(|_| CandidateDispatchError::Engine)?;
    if result.exit_code != Some(0) || !result.stderr.is_empty() {
        return Err(CandidateDispatchError::Engine);
    }
    Ok(result.stdout)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{container, pane, worker};
    use super::*;
    use serde_json::{Value, json};
    use std::{cell::Cell, future::ready};

    fn candidate(target: &BoxedProviderTarget) -> Candidate {
        Candidate {
            employee: target.employee.clone(),
            candidate_employee: Some(target.employee.clone()),
            container: Some(target.container.as_str().to_owned()),
            recorded_container: None,
            deployment: target.deployment.clone(),
            box_id: "b".repeat(64),
        }
    }

    fn engine_row(primary: &Value, state: bool) -> String {
        let mut labels = primary["Labels"].clone();
        labels["reverie.boxed.box"] = json!("b".repeat(64));
        json!([{ "Id": primary["Id"], "Config":{"Labels":labels}, "State":{"Running":state} }])
            .to_string()
    }

    struct Engine<'a> {
        target: &'a BoxedProviderTarget,
        meta: Value,
        appears: bool,
        stopped: Cell<bool>,
        reads: Cell<usize>,
    }

    impl<'a> Engine<'a> {
        fn new(target: &'a BoxedProviderTarget, appears: bool) -> Self {
            Self {
                target,
                meta: container(target),
                appears,
                stopped: Cell::new(false),
                reads: Cell::new(0),
            }
        }

        fn answer(&self, arguments: &[String], stop: bool) -> String {
            match arguments[0].as_str() {
                "exec" => self.presence(arguments),
                "container" if arguments[1] == "ls" => self.target.container.as_str().to_owned(),
                "container" if arguments.get(2).map(String::as_str) == Some("--format") => {
                    self.meta.to_string()
                }
                "container" if arguments[1] == "inspect" => {
                    engine_row(&self.meta, !self.stopped.get())
                }
                "container" if arguments[1] == "stop" => self.stop(arguments, stop),
                _ => panic!("unexpected candidate effect"),
            }
        }

        fn presence(&self, arguments: &[String]) -> String {
            assert!(arguments.iter().any(|argument| argument == "presence"));
            self.reads.set(self.reads.get() + 1);
            if self.appears && self.reads.get() > 1 {
                pane("observed-late")
            } else {
                "ABSENT\n".to_owned()
            }
        }

        fn stop(&self, arguments: &[String], stop: bool) -> String {
            assert!(stop);
            assert!(!self.appears);
            assert!(!self.stopped.replace(true));
            assert_eq!(
                arguments.last().map(String::as_str),
                Some(self.target.container.as_str())
            );
            String::new()
        }
    }

    #[tokio::test]
    async fn a_live_second_provider_observation_fences_the_stop() {
        let target = worker();
        let engine = Engine::new(&target, true);
        let result = release_with(&candidate(&target), &target, |arguments, _, stop| {
            ready(Ok::<_, CandidateDispatchError<()>>(
                engine.answer(&arguments, stop),
            ))
        })
        .await;
        assert_eq!(engine.reads.get(), 2);
        assert!(matches!(
            result,
            Err(ReleaseError::Effect(CandidateDispatchError::Changed))
        ));
    }

    #[tokio::test]
    async fn a_confirmed_empty_candidate_stops_and_is_checked_once_afterwards() {
        let target = worker();
        let engine = Engine::new(&target, false);
        let result = release_with(&candidate(&target), &target, |arguments, _, stop| {
            ready(Ok::<_, CandidateDispatchError<()>>(
                engine.answer(&arguments, stop),
            ))
        })
        .await;
        assert!(engine.stopped.get());
        assert_eq!(result.unwrap(), Outcome::Stopped);
    }
}
