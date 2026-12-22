//! Native Plans reads over the installed catalogue and shared quota actor.
mod gpu;

use super::{
    Office, Problem, Reply, headers, json_reply, plan_allocations::bound_accounts,
    serialize_success,
};
use crate::{owner_identity::now_ms, owner_sessions::SESSION_LOCK_WAIT};
use hyper::{HeaderMap, Method, Uri};
use reverie_application::{
    plan_history::{Service, rows},
    subscription_usage::{Reader, Selection},
};
use reverie_contracts::{
    plan_burn_v1,
    plan_forecast_v1::{MoveReceipt, MoveRequest},
    plan_report::{self, Report},
    subscription_profiles_v1::{PlanAccount, Provider},
};
use reverie_core::plan_burn::sampling::History as Costs;
use reverie_store::{
    chat_database::office_rooms::plan_coordinators,
    owner_account::office_identity::primary_timezone, plan_allocations::SavedSession, plan_cost,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::Mutex,
    time::{Instant, timeout},
};

const UNAVAILABLE: Problem = Problem::new(503, "Plan usage is unavailable");
const BAD_QUERY: Problem = Problem::new(400, "Invalid terminal Plans query");
const BAD_IMPACT: Problem = Problem::new(400, "session and to are required");
const MISSING_IMPACT: Problem = Problem::new(
    404,
    "No work rate for that session yet, or the session or plan is unknown",
);
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(2);
const MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(5);

pub(super) enum Query {
    Quota(Result<View, Problem>),
    Impact(Result<MoveRequest, Problem>),
}

pub(super) enum View {
    Browser,
    Terminal(Option<String>),
    Impact,
}

pub(super) fn view(method: &Method, uri: &Uri) -> Option<Query> {
    if *method != Method::GET {
        return None;
    }
    match uri.path() {
        "/api/plans" | "/api/v1/plans" => Some(Query::Quota(parse(uri.query()))),
        "/api/plans/move-impact" | "/api/v1/plans/move-impact" => {
            Some(Query::Impact(parse_impact(uri.query())))
        }
        _ => None,
    }
}

fn parse_impact(query: Option<&str>) -> Result<MoveRequest, Problem> {
    let mut query = headers::form_arguments(query).ok_or(BAD_IMPACT)?;
    let field = |value| match value {
        Some(Value::String(value)) if !value.is_empty() && value.encode_utf16().count() <= 200 => {
            Ok(value)
        }
        _ => Err(BAD_IMPACT),
    };
    let session_id = field(query.remove("session"))?;
    let to_id = field(query.remove("to"))?;
    query
        .is_empty()
        .then_some(MoveRequest { session_id, to_id })
        .ok_or(BAD_IMPACT)
}

fn parse(query: Option<&str>) -> Result<View, Problem> {
    let mut query = headers::form_arguments(query).ok_or(BAD_QUERY)?;
    match query.remove("view") {
        None => return Ok(View::Browser),
        Some(view) if view == "terminal" => {}
        _ => return Err(BAD_QUERY),
    }
    let name = match query.remove("name") {
        None => None,
        Some(Value::String(value)) if value.encode_utf16().count() <= 200 => Some(value),
        _ => return Err(BAD_QUERY),
    };
    query
        .is_empty()
        .then_some(View::Terminal(name))
        .ok_or(BAD_QUERY)
}

pub(super) struct Plans {
    reader: Reader,
    history: Service,
    refreshed: Arc<Mutex<Option<Instant>>>,
    codex: Option<PathBuf>,
}

impl Plans {
    pub(super) fn start(root: PathBuf) -> Option<Self> {
        Some(Self {
            reader: Reader::new(env!("CARGO_PKG_VERSION").into()),
            history: Service::start(root)?,
            refreshed: Arc::new(Mutex::new(None)),
            codex: codex_launcher(),
        })
    }

    pub(super) async fn settled(&self) {
        if let Some(receive) = self.history.settled() {
            let _ = receive.await;
        }
    }

    async fn read(&self, source: Source, impact: Option<MoveRequest>) -> Result<Snapshot, Problem> {
        let selections: Vec<_> = source.accounts.iter().map(Candidate::selection).collect();
        let readings = self
            .reader
            .observed(&selections, self.codex.clone())
            .await
            .into_readings(selections.len());
        self.refresh(selections);

        let at = now_ms();
        let accounts = source
            .accounts
            .into_iter()
            .zip(readings)
            .map(|(candidate, reading)| {
                rows::Account::observed(at, candidate.subject, reading.as_deref(), candidate.costs)
            })
            .collect();
        let request = rows::Request::current(at, accounts, source.coordinators, impact);
        let receive = self.history.current_rows(request).ok_or(UNAVAILABLE)?;
        let (accounts, impact) = timeout(SAMPLE_TIMEOUT, receive)
            .await
            .map_err(|_| UNAVAILABLE)?
            .map_err(|_| UNAVAILABLE)?
            .ok_or(UNAVAILABLE)?
            .into_quotas();
        Ok(Snapshot {
            at,
            accounts,
            time_zone: source.time_zone,
            gpu: Some(source.gpu),
            impact,
        })
    }

    fn refresh(&self, selections: Vec<Selection>) {
        let Ok(mut refresh) = self.refreshed.clone().try_lock_owned() else {
            return;
        };
        let now = Instant::now();
        if refresh.is_some_and(|last| now.duration_since(last) < MIN_REFRESH_INTERVAL) {
            return;
        }
        *refresh = Some(now);
        let reader = self.reader.clone();
        let codex = self.codex.clone();
        tokio::spawn(async move {
            let _refresh = refresh;
            let _ = reader.refresh(selections, codex).await;
        });
    }
}

impl Office {
    pub(super) async fn owner_plan_quotas(
        &self,
        query: Query,
        token: Option<&str>,
    ) -> Result<Reply, Problem> {
        let browser = self.subscription_profile_owner(token).await?;
        let (view, data) = self.plan_snapshot(query).await?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, now_ms()) {
            return Err(Problem::new(401, "Sign in first"));
        }
        drop(sessions);
        data.reply(view)
    }

    async fn plan_snapshot(&self, query: Query) -> Result<(View, Snapshot), Problem> {
        let (view, impact) = match query {
            Query::Quota(view) => (view?, None),
            Query::Impact(impact) => (View::Impact, Some(impact?)),
        };
        let plans = self.plan_quotas.as_ref().ok_or(UNAVAILABLE)?;
        let source = self
            .reader
            .read_from(Source::read)
            .await
            .map_err(|_| UNAVAILABLE)?;
        Ok((view, plans.read(source, impact).await?))
    }

    pub(super) async fn worker_plan_quotas(
        &self,
        query: Query,
        headers: &HeaderMap,
    ) -> Result<Reply, Problem> {
        let proof: super::worker::QuotaProof =
            match self.workers.quota_proof(headers, self.site.scheme()).await {
                Ok(proof) => proof,
                Err(refused) => return Ok(refused),
            };
        let impact = matches!(query, Query::Impact(_));
        let view = self.plan_snapshot(query).await;
        Ok(self
            .workers
            .quota_response(proof, move |session, all| {
                if impact && !all {
                    return Problem::new(403, "Access denied").reply();
                }
                view.and_then(|(view, mut data)| {
                    data.limit(session, all);
                    data.reply(view)
                })
                .unwrap_or_else(Problem::reply)
            })
            .await)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    #[serde(rename = "generatedAt")]
    at: u64,
    accounts: Vec<rows::Row>,
    time_zone: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu: Option<gpu::Summary>,
    #[serde(skip)]
    impact: Option<MoveReceipt>,
}

impl Snapshot {
    fn limit(&mut self, session: &str, all: bool) {
        if !all {
            self.accounts.retain(|account| account.has_session(session));
            self.gpu = None;
            self.impact = None;
        }
    }

    fn reply(self, view: View) -> Result<Reply, Problem> {
        let name = match view {
            View::Browser => return serialize_success(self),
            View::Impact => return serialize_success(self.impact.ok_or(MISSING_IMPACT)?),
            View::Terminal(name) => name,
        };
        let report = plan_report::render_rows(&self.accounts, self.time_zone, name, self.at as f64)
            .ok_or(UNAVAILABLE)?;
        match report {
            Report::List { text } => {
                serialize_success(json!({"result": self.accounts, "text": text}))
            }
            Report::Selected { index, text } => {
                let account = self.accounts.get(index).ok_or(UNAVAILABLE)?;
                serialize_success(json!({"result": account, "text": text}))
            }
            Report::Missing { text } => Ok(json_reply(404, &json!({"success":false,"error":text}))),
            Report::Ambiguous { text } => {
                Ok(json_reply(409, &json!({"success":false,"error":text})))
            }
        }
    }
}

struct Source {
    accounts: Vec<Candidate>,
    coordinators: HashSet<String>,
    time_zone: String,
    gpu: gpu::Summary,
}

impl Source {
    fn read(root: &Path) -> Result<Self, ()> {
        let mut costs = plan_cost::read(root).ok().flatten();
        let accounts = bound_accounts(root)?
            .into_iter()
            .map(|(account, sessions)| Candidate::new(account, sessions, costs.as_mut()))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            accounts,
            coordinators: plan_coordinators(root).unwrap_or_default(),
            time_zone: primary_timezone(root).unwrap_or_else(|_| "UTC".into()),
            gpu: gpu::read(now_ms()),
        })
    }
}

struct Candidate {
    directory: PathBuf,
    subject: rows::Subject,
    costs: Option<Vec<plan_burn_v1::Session>>,
}

impl Candidate {
    fn new(
        account: PlanAccount,
        saved: Vec<SavedSession>,
        costs: Option<&mut Costs>,
    ) -> Result<Self, ()> {
        let id = String::from_utf16(account.profile.id.units()).map_err(|_| ())?;
        let provider = account.profile.provider;
        let sessions: Vec<_> = saved
            .into_iter()
            .map(|row| rows::Session {
                id: row.id,
                name: row.name,
                mode: row.mode,
                status: row.status,
            })
            .collect();
        let costs = costs
            .filter(|_| provider == Provider::Anthropic)
            .map(|costs| session_costs(&sessions, costs));
        Ok(Self {
            directory: String::from_utf16(account.profile.config_dir.units())
                .map_err(|_| ())?
                .into(),
            subject: rows::Subject {
                profile_id: account.registered.then(|| id.clone()),
                id,
                label: String::from_utf16_lossy(account.label.units()),
                provider,
                acct_name: account.acct_name,
                is_default: account.is_default,
                sessions,
            },
            costs,
        })
    }

    fn selection(&self) -> Selection {
        Selection::new(
            self.subject.id.clone(),
            self.subject.provider.into(),
            self.directory.clone(),
        )
    }
}

fn session_costs(sessions: &[rows::Session], costs: &mut Costs) -> Vec<plan_burn_v1::Session> {
    let mut samples: Vec<_> = sessions
        .iter()
        .map(|session| plan_burn_v1::Session {
            id: session.id.clone(),
            name: session.name.clone(),
            costs: costs
                .remove(&session.id)
                .unwrap_or_default()
                .into_iter()
                .map(|sample| plan_burn_v1::Cost::Reading {
                    at: sample.at,
                    cost: sample.cost,
                })
                .collect(),
        })
        .collect();
    samples.sort_by_cached_key(|sample| sample.name.to_lowercase());
    samples
}

fn codex_launcher() -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("codex"))
        .find(|file| {
            fs::metadata(file).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
}
