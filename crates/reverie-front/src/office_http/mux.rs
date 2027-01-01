//! The terminal inventory routes: the standalone Office's inventory for its owner, and the
//! console's terminal management routes the paired front answers for every caller.
//!
//! Under the paired front the terminal owner (`OfficeTerminals`) holds the registry, the
//! reconciliation with tmux and the statistics sampler, so these routes ask it directly. The
//! console learns of a change from the owner's events, as it does when it asks itself.
use super::{
    Office, Problem, Reply,
    admission::{self, OwnerOnly},
    headers::path_component,
    json_reply,
};
use hyper::{HeaderMap, Method};
use reverie_application::office_terminals::{ProcessStatistics, sessions::DOCKER_PANE};
use reverie_contracts::{
    js_json::{self, Object, Value},
    terminal_api::{INVENTORY_PATH, RECONCILE_PATH, STATS_START_PATH, STATS_STOP_PATH},
    terminal_lane_v1::{
        Interval, MAX_PANES, MuxName, Pane, PanePid, Panes, Refusal, Row, Rows, SessionId,
    },
};
use reverie_core::office_access as access;
use reverie_host::tmux_observation;
use reverie_store::owner_account::office_identity::Role;
use serde::Serialize;
use serde_json::value::RawValue;
use std::time::Duration;
use tokio::time::timeout;

const UNAVAILABLE: Problem = Problem::new(503, "Terminal metadata is unavailable");
/// The console's sampling interval for the statistics it relays (`STATS_COLLECTION_INTERVAL_MS`).
const SAMPLING_MS: u32 = 2_000;
const AVAILABLE_WAIT: Duration = Duration::from_secs(1);
/// The console kept these routes to the owner. In separate-workspace mode it also required an
/// administrator, a role only the console's own sign-in knows, so this Office admits nobody then.
const WORDS: OwnerOnly = OwnerOnly {
    separate: "Office terminals are unavailable in separate-workspace mode",
    alone: "Only the owner may do this",
    busy: "Office terminals are unavailable",
};

/// The console's route pattern of ending one session.
const END_PATTERN: &str = "/api/mux-sessions/:sessionId";
/// The longest session id segment the route reads, as the console's router bounds a parameter.
const MAX_ID: usize = 512;

/// A terminal management route the console registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Manage {
    List,
    Reconcile,
    StatsStart,
    StatsStop,
    /// End one session, named by the raw path segment.
    End(String),
}

impl Manage {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (&Method::GET, INVENTORY_PATH) => Some(Self::List),
            (&Method::POST, RECONCILE_PATH) => Some(Self::Reconcile),
            (&Method::POST, STATS_START_PATH) => Some(Self::StatsStart),
            (&Method::POST, STATS_STOP_PATH) => Some(Self::StatsStop),
            (&Method::DELETE, _) => path
                .strip_prefix(INVENTORY_PATH)?
                .strip_prefix('/')
                .filter(|segment| !segment.is_empty() && !segment.contains('/'))
                .map(|segment| Self::End(segment.to_owned())),
            _ => None,
        }
    }

    /// The route as the shared access rules name it.
    fn access(&self) -> access::Route<'static> {
        match self {
            Self::List => admission::route("GET", INVENTORY_PATH),
            Self::Reconcile => admission::route("POST", RECONCILE_PATH),
            Self::StatsStart => admission::route("POST", STATS_START_PATH),
            Self::StatsStop => admission::route("POST", STATS_STOP_PATH),
            Self::End(_) => admission::route("DELETE", END_PATTERN),
        }
    }
}

#[derive(Serialize)]
struct Success<T> {
    success: bool,
    data: T,
}

fn success(data: &impl Serialize) -> Reply {
    json_reply(
        200,
        &Success {
            success: true,
            data,
        },
    )
}

/// The console's answer to a terminal request its owner refused.
fn refused(refusal: &Refusal) -> Reply {
    admission::refusal(refusal.status(), "OPERATION_FAILED", refusal.error())
}

/// The console's answer to an end: whether a session was ended. It has no envelope.
#[derive(Serialize)]
struct Killed {
    killed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Inventory {
    sessions: Box<RawValue>,
    mux_available: bool,
}

impl Office {
    /// Answer one terminal management route for every caller, with the console's admission.
    pub(super) async fn manage_terminals(&self, route: Manage, headers: &HeaderMap) -> Reply {
        if let Err(refusal) = self.admit_owner(route.access(), headers, &WORDS).await {
            return refusal;
        }
        let terminals = &self.office_terminals;
        match route {
            Manage::List => self.listed_terminals().await,
            Manage::Reconcile => match terminals.mux() {
                Some(mux) => match mux.reconcile().await {
                    Ok(result) => success(&result),
                    Err(refusal) => refused(&refusal),
                },
                None => refused(&Refusal::UNAVAILABLE),
            },
            Manage::StatsStart => match Interval::from_millis(SAMPLING_MS) {
                Some(interval) => {
                    terminals.statistics().start(interval);
                    success(&serde_json::json!({}))
                }
                None => refused(&Refusal::INVALID),
            },
            Manage::StatsStop => {
                terminals.statistics().stop();
                success(&serde_json::json!({}))
            }
            Manage::End(segment) => {
                let Some(mux) = terminals.mux() else {
                    return refused(&Refusal::UNAVAILABLE);
                };
                // An id no session can have names no session, as an unknown one does.
                let id = path_component(&segment, MAX_ID).and_then(|id| SessionId::parse(&id));
                let killed = match id {
                    Some(id) => mux.end(&id).await,
                    None => false,
                };
                json_reply(200, &Killed { killed })
            }
        }
    }

    /// The registered sessions, each with the statistics the owner confirms for its pane, and
    /// whether tmux runs here.
    async fn listed_terminals(&self) -> Reply {
        let Some(mux) = self.office_terminals.mux() else {
            return refused(&Refusal::UNAVAILABLE);
        };
        let available = timeout(AVAILABLE_WAIT, tmux_observation::available());
        let mux_available = available.await.unwrap_or(false);
        let statistics = self.office_terminals.statistics();
        match inventory_rows(mux.rows(), Some(statistics)).await {
            Ok(sessions) => success(&Inventory {
                sessions,
                mux_available,
            }),
            Err(problem) => problem.reply(),
        }
    }

    pub(super) async fn mux_inventory(&self, token: Option<&str>) -> Result<Reply, Problem> {
        self.require_mux_owner(token).await?;
        let (sessions, mux_available) = tokio::join!(
            self.reader.read_from(|root| {
                reverie_store::mux_metadata::SavedMuxSessions::read(root)
                    .map(|saved| saved.into_rows().collect::<Vec<_>>())
                    .map_err(|_| ())
            }),
            timeout(Duration::from_secs(1), tmux_observation::available()),
        );
        let mux_available = mux_available.unwrap_or(false);
        let statistics = mux_available.then(|| self.office_terminals.statistics());
        let sessions = inventory_rows(sessions.map_err(|_| UNAVAILABLE)?, statistics).await?;
        self.require_mux_owner(token).await?;
        let inventory = Inventory {
            sessions,
            mux_available,
        };
        Ok(json_reply(200, &inventory))
    }

    pub(super) async fn require_mux_owner(&self, token: Option<&str>) -> Result<(), Problem> {
        let caller = self.device_access(token).await?;
        if caller.account.identity.role == Role::Owner {
            Ok(())
        } else {
            Err(Problem::new(403, "Only an owner can view Office terminals"))
        }
    }
}

/// The saved rows, each with the statistics the terminal owner confirms for its registered
/// pane. Saved statistics and private launch receipts are never passed on.
async fn inventory_rows(
    mut rows: Vec<Object>,
    statistics: Option<&ProcessStatistics>,
) -> Result<Box<RawValue>, Problem> {
    let asked = rows
        .iter()
        .filter_map(registered_pane)
        .take(MAX_PANES)
        .collect::<Vec<_>>();
    let sample = match (statistics, Panes::try_new(asked)) {
        (Some(statistics), Some(asked)) if !asked.as_slice().is_empty() => {
            statistics.read(&asked).await
        }
        _ => Rows::default(),
    };
    for row in &mut rows {
        let pane = registered_pane(row);
        row.remove_named("stats");
        row.remove_named(DOCKER_PANE);
        let stats = sample
            .as_slice()
            .iter()
            .find(|stats| Some(stats.pane()) == pane.as_ref());
        if let Some(stats) = stats {
            row.set("stats", Value::Object(project_stats(stats)));
        }
    }
    let mut json = String::new();
    js_json::stringify(
        &Value::Array(rows.into_iter().map(Value::Object).collect()),
        &mut json,
    );
    RawValue::from_string(json).map_err(|_| UNAVAILABLE)
}

/// The pane a saved row registers: an Office session name and a whole process id.
fn registered_pane(row: &Object) -> Option<Pane> {
    let (Some(Value::String(name)), Some(Value::Number(pid))) =
        (row.get("muxName"), row.get("pid"))
    else {
        return None;
    };
    let whole = pid.fract() == 0.0 && (2.0..=f64::from(i32::MAX)).contains(pid);
    Some(Pane {
        mux_name: MuxName::parse(&String::from_utf16(name).ok()?)?,
        pid: PanePid::try_new(whole.then_some(*pid as i32)?)?,
    })
}

fn project_stats(stats: &Row) -> Object {
    let mut record = Object::default();
    record.set("memoryMB", Value::Number(stats.memory_mb()));
    record.set("cpuPercent", Value::Number(stats.cpu_percent()));
    record.set("childCount", Value::Number(f64::from(stats.child_count())));
    record.set("updatedAt", Value::Number(stats.updated_at() as f64));
    record
}
