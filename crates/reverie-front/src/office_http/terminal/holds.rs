use super::registry::LiveRegistration;
use super::{CHANGED, NOT_FOUND, Office, Problem, Reply, office_socket_name, route_id, session_id};
use crate::office_http::{json_reply, read_json};
use hyper::{Method, Request, Uri, body::Incoming};
use reverie_contracts::terminal_api::{
    PROVIDER_HOLD_SUFFIX, ProviderDecisionView, ProviderHoldKind, ProviderReconcileRequest,
    SESSION_PREFIX, SHELL_RECOVER_SUFFIX, provider_presence_labels,
};
use reverie_core::session_terminal::provider::{Claim, Decision, Presence};
use reverie_host::{
    tmux_input::{Input, IssuedInput, start_registered},
    tmux_observation::{RegisteredPane, registered_live_pane},
};
use reverie_store::{
    mux_metadata::{SavedMuxSessions, SavedPaneBinding},
    terminal_holds::SavedTerminalHolds,
};
use serde::Serialize;
use serde_json::json;

mod registry;
pub(super) use registry::{ProviderAuthority, Recoveries};

const UNAVAILABLE: Problem = Problem::new(503, "Terminal recovery is unavailable");

pub(in crate::office_http) struct ProviderRoute {
    path: String,
    id: Result<String, Problem>,
    write: bool,
}

impl ProviderRoute {
    pub(in crate::office_http) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if method != Method::GET && method != Method::POST {
            return None;
        }
        let raw = route_id(uri, PROVIDER_HOLD_SUFFIX)?;
        Some(Self {
            path: format!("{SESSION_PREFIX}{raw}{PROVIDER_HOLD_SUFFIX}"),
            id: session_id(raw),
            write: method == Method::POST,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Selection {
    saved: SavedTerminalHolds,
    binding: Option<SavedPaneBinding>,
}

impl Selection {
    pub(super) fn binding(&self) -> Option<&SavedPaneBinding> {
        self.binding.as_ref()
    }

    pub(super) fn owner(&self) -> Option<&[u16]> {
        self.binding.as_ref().and_then(SavedPaneBinding::owner)
    }

    pub(super) fn mode(&self) -> Option<&[u16]> {
        self.saved.mode()
    }

    pub(super) fn launch_clear(&self) -> bool {
        self.saved.provider.is_none()
    }

    fn read(root: &std::path::Path, id: &str) -> Result<Option<Self>, ()> {
        let Some(saved) = SavedTerminalHolds::read(root, id).map_err(|_| ())? else {
            return Ok(None);
        };
        Ok(Some(Self::local(saved, || {
            SavedMuxSessions::read(root).ok()?.pane_binding(id)
        })))
    }

    pub(super) fn local(
        saved: SavedTerminalHolds,
        observe: impl FnOnce() -> Option<SavedPaneBinding>,
    ) -> Self {
        let worker =
            std::env::var_os("REVERIE_WORKER_SOCKET").is_some_and(|value| !value.is_empty());
        let binding = (!worker && !saved.owner_stop_pending && !saved.terminal_input)
            .then(observe)
            .flatten()
            .filter(|binding| saved.admits_local_pane(binding));
        Self { saved, binding }
    }

    async fn pane(&self) -> Option<RegisteredPane> {
        let binding = self.binding.as_ref()?;
        registered_live_pane(&office_socket_name(), &binding.mux_name, binding.pid).await
    }
}

#[derive(Default)]
struct Observation {
    presence: Option<Presence>,
    last: Option<Decision>,
    live: bool,
}

impl Office {
    pub(super) async fn write_registered_pane(
        &self,
        id: &str,
        selected: &Selection,
        pane: &LiveRegistration,
        command: Input,
        composer: Option<&reverie_contracts::tmux_panes::PaneGeometry>,
        on_issue: impl FnOnce(&ProviderAuthority) -> bool,
    ) -> Option<IssuedInput> {
        let mut registry = self.terminals.recovery.lock().await;
        let authority = registry.provider_authority(id, selected, pane)?;
        if !on_issue(&authority) {
            return None;
        }
        let socket = office_socket_name();
        match composer {
            Some(geometry) => reverie_host::tmux_input::start_registered_at_composer(
                &socket, &pane.pane, geometry, command,
            ),
            None => start_registered(&socket, &pane.pane, command),
        }
    }

    pub(in crate::office_http) async fn provider_hold(
        &self,
        route: ProviderRoute,
        same_origin: bool,
        token: Option<&str>,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        if route.write && !same_origin {
            return Err(Problem::ORIGIN);
        }
        self.require_mux_owner(token).await?;
        let id = route.id?;
        let _permit = self
            .terminals
            .requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| UNAVAILABLE)?;
        let claim = if route.write {
            Some(
                read_json::<ProviderReconcileRequest>(request)
                    .await?
                    .observation
                    .into(),
            )
        } else {
            None
        };
        let selected = self.recovery_selection(&id).await?;
        self.require_mux_owner(token).await?;
        let (observed, result) = match claim {
            Some(claim) => {
                let (observed, result) = self
                    .reconcile_provider(&id, selected.clone(), claim, token)
                    .await?;
                (observed, Some(result))
            }
            None => (
                self.provider_hold_status(&id, &selected, token).await?,
                None,
            ),
        };
        Ok(hold_reply(id, route.path, selected, observed, result))
    }

    pub(super) async fn recovery_selection(&self, id: &str) -> Result<Selection, Problem> {
        let selected = id.to_owned();
        if let Some(value) = self
            .reader
            .read_from(move |root| Selection::read(root, &selected))
            .await
            .map_err(|_| UNAVAILABLE)?
        {
            return Ok(value);
        }
        self.terminals.recovery.lock().await.remove(id);
        Err(NOT_FOUND)
    }

    async fn provider_hold_status(
        &self,
        id: &str,
        selected: &Selection,
        token: Option<&str>,
    ) -> Result<Observation, Problem> {
        let probe = self
            .terminals
            .recovery
            .lock()
            .await
            .has_presence(id, selected);
        let pane = if probe {
            self.confirm_recovery_pane(id, selected, token).await?
        } else {
            None
        };
        self.require_mux_owner(token).await?;
        Ok(self
            .terminals
            .recovery
            .lock()
            .await
            .status(id, selected, pane.as_ref(), probe))
    }

    async fn reconcile_provider(
        &self,
        id: &str,
        selected: Selection,
        claim: Claim,
        token: Option<&str>,
    ) -> Result<(Observation, Decision), Problem> {
        if selected.saved.provider.is_none() {
            self.terminals.recovery.lock().await.remove(id);
            return Ok((Observation::default(), Decision::NotHeld));
        }
        let mut recoveries = self.terminals.recovery.lock().await;
        let ticket = recoveries.begin(id, &selected);
        if claim == Claim::Withdraw {
            return recoveries
                .finish(id, &selected, &ticket, claim, None)
                .ok_or(CHANGED);
        }
        drop(recoveries);
        let pane = self.confirm_recovery_pane(id, &selected, token).await?;
        self.terminals
            .recovery
            .lock()
            .await
            .finish(id, &selected, &ticket, claim, pane)
            .ok_or(CHANGED)
    }

    pub(super) async fn confirm_recovery_pane(
        &self,
        id: &str,
        selected: &Selection,
        token: Option<&str>,
    ) -> Result<Option<LiveRegistration>, Problem> {
        let probe = self.pane_probe(id).await;
        let before = selected.pane().await;
        if self.recovery_selection(id).await? != *selected {
            return Err(CHANGED);
        }
        self.require_mux_owner(token).await?;
        let after = if before.is_some() {
            selected.pane().await
        } else {
            None
        };
        if before != after || self.recovery_selection(id).await? != *selected {
            return Err(CHANGED);
        }
        self.require_mux_owner(token).await?;
        let Some(binding) = selected.binding() else {
            return Ok(None);
        };
        self.complete_pane_probe(probe, after.map(|pane| (binding.clone(), pane)))
            .await
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HoldView {
    session_id: String,
    status_source: &'static str,
    launch_held: bool,
    hold_kind: Option<&'static str>,
    input_held: bool,
    owner_stop_pending: bool,
    terminal_input_held: bool,
    presence: Option<&'static str>,
    last_reconciliation: Option<ProviderDecisionView>,
    reconcile: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shell_recovery: Option<serde_json::Value>,
    #[serde(flatten)]
    result: Option<ProviderDecisionView>,
}

fn hold_reply(
    id: String,
    path: String,
    selected: Selection,
    observed: Observation,
    result: Option<Decision>,
) -> Reply {
    let hold = selected.saved;
    let shell_recovery = path
        .strip_suffix(PROVIDER_HOLD_SUFFIX)
        .filter(|_| hold.can_check_shell())
        .map(|prefix| json!({"method":"POST","path":format!("{prefix}{SHELL_RECOVER_SUFFIX}")}));
    let view = HoldView {
        session_id: id,
        status_source: if observed.live { "live" } else { "saved" },
        launch_held: hold.provider.is_some(),
        hold_kind: hold.provider.map(ProviderHoldKind::name),
        input_held: hold.provider.is_some() && observed.presence.is_none(),
        owner_stop_pending: hold.owner_stop_pending,
        terminal_input_held: hold.terminal_input,
        presence: observed
            .presence
            .map(|presence| provider_presence_labels(presence).0),
        last_reconciliation: observed.last.map(Into::into),
        reconcile: selected.binding.is_some().then(|| {
            json!({
                "method":"POST", "path":path, "observations":["auto","running","not-running"]
            })
        }),
        shell_recovery,
        result: result.map(Into::into),
    };
    json_reply(200, &json!({"success":true,"data":view}))
}
