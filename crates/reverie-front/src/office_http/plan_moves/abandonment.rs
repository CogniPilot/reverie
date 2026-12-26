//! Owner abandonment in the standalone Office.
use super::{BrowserHeaders, MISSING, Office, Problem, Reply};
use crate::owner_identity::now_ms;
use hyper::{Method, Request, body::Incoming};
use reverie_contracts::plan_move_status::{
    ABANDON_RESPONSE_SECONDS, AbandonInput, abandon_id as path_abandon_id, valid_id,
};
use reverie_core::plan_move::abandonment::{self, Effect, Evidence, Failure, Key};
use reverie_host::{
    engine_metadata::{BoxedProviderTarget, CandidateDispatchError, release_plan_candidate},
    office_docker_command::PackagedDockerCommand,
    plan_candidate_release::{Candidate, ReleaseError},
};
use reverie_owner_sessions::{BrowserTicket, OfficeSessions};
use reverie_store::plan_move_journal::owner_abandonment::{self as journal, SavedMove};
use serde::Serialize;
use serde_json::{json, value::RawValue};
use std::{path::PathBuf, time::Duration};
use tokio::sync::{Mutex, MutexGuard, mpsc};

const HELD: Problem = Problem::new(
    409,
    "The move journal did not confirm the abandonment; the move is still held",
);
const UNCONFIRMED_CANDIDATE: Problem = Problem::new(
    409,
    "The candidate laptop could not be confirmed; the move is still held",
);
const REVOKED: Problem = Problem::new(403, "The owner sign-in changed while abandoning the move");

pub(in crate::office_http) fn abandon_id<'a>(method: &Method, path: &'a str) -> Option<&'a str> {
    if *method != Method::POST {
        return None;
    }
    path_abandon_id(path)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClosedReply {
    success: bool,
    data: Box<RawValue>,
    message: &'static str,
    allowed_actions: [&'static str; 1],
}

struct Operation<'a> {
    office: &'a Office,
    root: PathBuf,
    token: &'a str,
    browser: BrowserTicket,
    key: Key,
    saved: Mutex<SavedMove>,
}

impl Office {
    pub(in crate::office_http) async fn abandon_plan_move(
        &self,
        raw_id: &str,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        let proof = self.site.admit(request.headers())?;
        let token = proof.token.map(str::to_owned);
        let browser = self.plan_move_owner(proof).await?;
        let token = token.ok_or(REVOKED)?;
        let id = super::super::headers::path_component(raw_id, 300)
            .filter(|id| valid_id(id))
            .ok_or(MISSING)?;
        let bytes = super::super::read_json_body(request, 1024).await?;
        let input: AbandonInput = serde_json::from_slice(&bytes)
            .map_err(|_| Problem::new(400, "Supply an employee ID for the move"))?;
        if !valid_id(&input.employee_id) {
            return Err(Problem::new(400, "Supply an employee ID for the move"));
        }
        let key = Key {
            id,
            employee: input.employee_id,
            owner: None,
        };
        let operation = Operation::load(self, key, &token, browser.ticket).await?;
        let _ = long_response.try_send(Duration::from_secs(ABANDON_RESPONSE_SECONDS));
        operation.run().await
    }
}

impl<'a> Operation<'a> {
    async fn load(
        office: &'a Office,
        key: Key,
        token: &'a str,
        browser: BrowserTicket,
    ) -> Result<Self, Problem> {
        let owner = office.input_owner.clone();
        let selected = key.clone();
        let (root, saved) = office
            .reader
            .read_from(move |root| {
                let saved = journal::load(root, &owner, &selected).map_err(|_| ())?;
                Ok((root.to_owned(), saved))
            })
            .await
            .map_err(|_| HELD)?;
        Ok(Self {
            office,
            root,
            token,
            browser,
            key,
            saved: Mutex::new(saved.ok_or(MISSING)?),
        })
    }

    async fn run(&self) -> Result<Reply, Problem> {
        let saved = self.saved.lock().await;
        let can_abandon = saved.can_abandon();
        let current = saved.after_restart(&self.root).map_err(|_| HELD)?;
        drop(saved);
        let result = abandonment::abandon(
            &self.office.plan_activity,
            &self.key,
            Some(current),
            can_abandon,
            |action| self.effect(action),
        )
        .await;
        if let Err(error) = result {
            return refusal(error);
        }
        self.authorized().await?;
        let data = self
            .saved
            .lock()
            .await
            .public_result(&self.root)
            .map_err(|_| HELD)?;
        let data = RawValue::from_string(data).map_err(|_| HELD)?;
        Ok(super::super::json_reply(
            200,
            &ClosedReply {
                success: true,
                data,
                message: "The move is closed. Rebuild the laptop to discard what the move left behind.",
                allowed_actions: ["rebuild"],
            },
        ))
    }

    async fn authorized(&self) -> Result<(), Problem> {
        let request = BrowserHeaders {
            token: Some(self.token),
            device: None,
            same_origin: true,
        };
        let status = self.office.plan_move_owner(request).await?;
        (status.ticket == self.browser).then_some(()).ok_or(REVOKED)
    }

    async fn effect(&self, action: Effect) -> Result<Evidence, Problem> {
        self.authorized().await?;
        let mut saved = self.saved.lock().await;
        match action {
            Effect::Read => {
                let root = self.root.clone();
                let owner = self.office.input_owner.clone();
                let key = self.key.clone();
                *saved = tokio::task::spawn_blocking(move || journal::load(&root, &owner, &key))
                    .await
                    .map_err(|_| HELD)?
                    .map_err(|_| HELD)?
                    .ok_or(MISSING)?;
                Ok(Evidence::Record(saved.record()))
            }
            Effect::ReleaseCandidate => self.release(&saved).await.map(|()| Evidence::Acknowledged),
            Effect::Commit => {
                *saved = self.commit(saved.clone()).await?;
                Ok(Evidence::Record(saved.record()))
            }
            Effect::Publish => Ok(Evidence::Acknowledged),
        }
    }

    async fn commit(&self, saved: SavedMove) -> Result<SavedMove, Problem> {
        let root = self.root.clone();
        let owner = self.office.input_owner.clone();
        let sessions = self.office.sessions.clone();
        let browser = self.browser.clone();
        tokio::task::spawn_blocking(move || {
            let draft = saved.prepare(&root, &owner, now_ms()).map_err(|_| HELD)?;
            let guard = sessions.try_lock().map_err(|_| REVOKED)?;
            require_live(&guard, &browser)?;
            let write = draft.publish(&root, &owner).map_err(|_| HELD)?;
            drop(guard);
            write.confirm().map_err(|_| HELD)
        })
        .await
        .map_err(|_| HELD)?
    }

    async fn release(&self, saved: &SavedMove) -> Result<(), Problem> {
        if !saved.can_abandon() {
            return Err(HELD);
        }
        let Some(target) = saved.candidate().map_err(|_| HELD)? else {
            return Ok(());
        };
        let boxed = self
            .office
            .workers
            .plan_box()
            .ok_or(UNCONFIRMED_CANDIDATE)?;
        if boxed.deployment != target.deployment {
            return Err(UNCONFIRMED_CANDIDATE);
        }
        let candidate = Candidate {
            employee: self.key.employee.clone(),
            candidate_employee: Some(target.binding.employee_id.clone()),
            container: Some(target.binding.container_id.clone()),
            recorded_container: self.recorded()?,
            deployment: boxed.deployment.clone(),
            box_id: boxed.box_id.clone(),
        };
        let original = BoxedProviderTarget::new(
            &target.binding,
            target.image,
            &boxed.deployment,
            target.probe,
            target.home,
        )
        .map_err(|_| UNCONFIRMED_CANDIDATE)?;
        release_plan_candidate(&candidate, &original, |arguments, timeout, stop| {
            if self.office.workers.plan_box().as_ref() != Some(&boxed) {
                return Err(UNCONFIRMED_CANDIDATE);
            }
            saved
                .require_current(&self.root, &self.office.input_owner)
                .map_err(|_| HELD)?;
            if stop && self.recorded()? == candidate.container {
                return Err(UNCONFIRMED_CANDIDATE);
            }
            let _guard = self.session()?;
            PackagedDockerCommand::start(arguments, None, timeout)
                .map_err(|_| UNCONFIRMED_CANDIDATE)
        })
        .await
        .map_err(release_error)?;
        Ok(())
    }

    fn recorded(&self) -> Result<Option<String>, Problem> {
        journal::recorded_container(&self.root, &self.office.input_owner, &self.key.employee)
            .map(|id| id.map(|id| id.as_str().to_owned()))
            .map_err(|_| UNCONFIRMED_CANDIDATE)
    }

    fn session(&self) -> Result<MutexGuard<'_, OfficeSessions>, Problem> {
        let guard = self.office.sessions.try_lock().map_err(|_| REVOKED)?;
        require_live(&guard, &self.browser)?;
        Ok(guard)
    }
}

fn require_live(sessions: &OfficeSessions, browser: &BrowserTicket) -> Result<(), Problem> {
    sessions
        .browser_is_live(browser, now_ms())
        .then_some(())
        .ok_or(REVOKED)
}

fn release_error(error: ReleaseError<CandidateDispatchError<Problem>>) -> Problem {
    match error {
        ReleaseError::Effect(CandidateDispatchError::Admission(problem)) => problem,
        _ => UNCONFIRMED_CANDIDATE,
    }
}

fn refusal(error: Failure<Problem>) -> Result<Reply, Problem> {
    let problem = match error {
        Failure::Effect(problem) => problem,
        failure => {
            let (status, message) = failure.refusal().expect("a native plan refusal");
            Problem::new(status, message)
        }
    };
    if problem.status == 409 {
        return Ok(super::super::json_reply(
            409,
            &json!({
                "success": false,
                "error": problem.error,
                "allowedActions": ["status"]
            }),
        ));
    }
    Err(problem)
}
