//! Read-only preview of the current source through the standalone Office.
use super::{BrowserHeaders, Office, Problem, Reply, serialize_success};
use crate::{office_http::worker::PlanBox, owner_identity::now_ms};
use hyper::{Method, Request, body::Incoming};
use reverie_contracts::{
    js_json,
    plan_move_status::{
        PREVIEW, PREVIEW_RESPONSE_SECONDS, PreviewDestination, PreviewInput, valid_id,
    },
};
use reverie_host::{
    office_docker_command::PackagedDockerCommand,
    plan_source_observation::{EngineSource, EngineSourceError, Failure, Observation},
};
use reverie_owner_sessions::{BrowserTicket, OfficeSessions};
use reverie_routes::subscription_profiles::{installed_plan_request, observe_selected_plan};
use reverie_store::boxed_worker::{PlanPreviewSource, plan_preview_source};
use serde::Serialize;
use serde_json::value::RawValue;
use std::time::Duration;
use tokio::sync::{MutexGuard, mpsc};

mod activity;
mod destination;
mod images;

const UNAVAILABLE: Problem = Problem::new(503, "Move preview is unavailable");
const SOURCE_CHANGED: Problem = Problem::new(
    409,
    "The current employee plan source could not be confirmed",
);
const REVOKED: Problem = Problem::new(
    403,
    "The owner sign-in changed while reading the move preview",
);
const INVALID: Problem = Problem::new(400, "Supply the employee ID and current session ID");
const COMMAND_MS: u32 = 10_000;

pub(in crate::office_http) fn is_preview(method: &Method, path: &str) -> bool {
    *method == Method::POST && path == PREVIEW
}

#[derive(PartialEq, Eq)]
struct Selected {
    source: PlanPreviewSource,
    account: String,
    login: String,
}

struct Preview<'a> {
    office: &'a Office,
    token: String,
    browser: BrowserTicket,
    input: PreviewInput,
    installation: PlanBox,
    selected: Selected,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    backend: &'static str,
    session_id: &'a str,
    session_generation: u64,
    name: Box<RawValue>,
    account: Box<RawValue>,
    working: bool,
    mode: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<PreviewDestination>,
}

impl Office {
    pub(in crate::office_http) async fn preview_plan_move(
        &self,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        let proof = self.site.admit(request.headers())?;
        let token = proof.token.map(str::to_owned);
        let browser = self.plan_move_owner(proof).await?;
        let wire = super::super::read_json_body(request, 1024).await?;
        let input: PreviewInput = serde_json::from_slice(&wire).map_err(|_| INVALID)?;
        if !valid_id(&input.employee_id)
            || !valid_id(&input.session_id)
            || input.to_account.as_deref().is_some_and(|id| !valid_id(id))
        {
            return Err(INVALID);
        }
        let installation = self.workers.plan_box().ok_or(UNAVAILABLE)?;
        let _ = long_response.try_send(Duration::from_secs(PREVIEW_RESPONSE_SECONDS));
        let selected = select(self, &input).await?;
        Preview {
            office: self,
            token: token.ok_or(REVOKED)?,
            browser: browser.ticket,
            input,
            installation,
            selected,
        }
        .run()
        .await
    }
}

async fn select(office: &Office, input: &PreviewInput) -> Result<Selected, Problem> {
    let owner = office.input_owner.clone();
    let input = input.clone();
    office
        .reader
        .read_from(move |root| {
            owner.check(root).map_err(|_| ())?;
            let Some(source) = plan_preview_source(root, &input).map_err(|_| ())? else {
                return Ok(None);
            };
            let request = installed_plan_request(root).ok_or(())?;
            let Some(account) = observe_selected_plan(&request, &source.selection)
                .map_err(|_| ())?
                .filter(|account| account.profile.provider == source.provider)
            else {
                return Ok(None);
            };
            let mut id = String::new();
            js_json::quote(&mut id, account.profile.id.units());
            owner.check(root).map_err(|_| ())?;
            Ok(Some(Selected {
                source,
                account: id,
                login: account.real_dir,
            }))
        })
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(SOURCE_CHANGED)
}

impl Preview<'_> {
    async fn run(&self) -> Result<Reply, Problem> {
        let observed = self
            .target()?
            .preview(|_, arguments| self.command(arguments), || self.activity())
            .await
            .map_err(observation_error)?;
        self.current().await?;
        let working = match observed {
            Observation::Running { provider, .. } => !provider.confirmed_idle(),
            Observation::Stopped { .. } => false,
            Observation::ProviderUnavailable => return Err(SOURCE_CHANGED),
        };
        let destination = match self.input.to_account.as_deref() {
            Some(id) => Some(self.destination(id).await?),
            None => None,
        };
        self.snapshot(working, destination)
    }

    fn target(&self) -> Result<EngineSource, Problem> {
        EngineSource::published(
            &self.selected.source.worker.original,
            &self.installation.deployment,
            &self.installation.box_id,
        )
        .ok_or(SOURCE_CHANGED)
    }

    async fn current(&self) -> Result<(), Problem> {
        let proof = BrowserHeaders {
            token: Some(&self.token),
            device: None,
            same_origin: true,
        };
        let owner = self.office.plan_move_owner(proof).await?;
        if owner.ticket != self.browser {
            return Err(REVOKED);
        }
        let selected = select(self.office, &self.input).await?;
        if selected != self.selected
            || self.office.workers.plan_box().as_ref() != Some(&self.installation)
        {
            return Err(SOURCE_CHANGED);
        }
        Ok(())
    }

    async fn command(&self, arguments: Vec<String>) -> Result<Option<String>, Problem> {
        self.current().await?;
        let command = {
            let _sessions = self.session()?;
            PackagedDockerCommand::start(arguments, None, COMMAND_MS)
        };
        let Ok(command) = command else {
            return Ok(None);
        };
        let Ok(result) = command.finish().await else {
            return Ok(None);
        };
        Ok(
            (result.exit_code == Some(0) && result.signal.is_none() && result.stderr.is_empty())
                .then_some(result.stdout),
        )
    }

    fn session(&self) -> Result<MutexGuard<'_, OfficeSessions>, Problem> {
        let sessions = self.office.sessions.try_lock().map_err(|_| REVOKED)?;
        if !sessions.browser_is_live(&self.browser, now_ms()) {
            return Err(REVOKED);
        }
        Ok(sessions)
    }

    fn snapshot(
        &self,
        working: bool,
        destination: Option<PreviewDestination>,
    ) -> Result<Reply, Problem> {
        let _sessions = self.session()?;
        let source = &self.selected.source;
        let binding = source.worker.worker.binding();
        serialize_success(Snapshot {
            backend: "docker",
            session_id: &binding.session_id,
            session_generation: binding.session_generation,
            name: raw(&source.name)?,
            account: raw(&self.selected.account)?,
            working,
            mode: &source.mode,
            model: source.model.as_deref().map(raw).transpose()?,
            destination,
        })
    }
}

fn raw(wire: &str) -> Result<Box<RawValue>, Problem> {
    RawValue::from_string(wire.to_owned()).map_err(|_| UNAVAILABLE)
}

fn observation_error(error: Failure<EngineSourceError<Problem>>) -> Problem {
    match error {
        Failure::Effect(EngineSourceError::Read(problem)) => problem,
        Failure::Effect(EngineSourceError::UnsupportedProbe) => Problem::new(
            409,
            "Upgrade the source laptop to the current worker image before moving its plan",
        ),
        _ => SOURCE_CHANGED,
    }
}
