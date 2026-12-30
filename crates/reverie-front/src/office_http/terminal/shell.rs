//! The owner Shell action for a saved local tab.
mod metadata;
mod recover;
use super::{CHANGED, NOT_FOUND, Office, Problem, Reply, office_socket_name, route_id, session_id};
use crate::office_http::json_reply;
use hyper::{Method, Uri};
use reverie_contracts::{
    provider_launch::{fingerprint, shell::Mark},
    terminal_api::{SHELL_RECOVER_SUFFIX, SHELL_SUFFIX},
};
use reverie_core::{
    provider_launch::Publication, terminal_reconcile::local_name_fragment,
    terminal_registry::PaneMutation,
};
use reverie_host::{
    local_shell::Program,
    tmux_input::InputOutcome,
    tmux_observation::{
        RegisteredPane, ShellCommand, ShellLaunch, ShellTarget, TmuxSessionSetup, inspect_shell,
        published_shell,
    },
};
use reverie_store::{
    local_shell::{LaunchIntent, Prepared, SavedShell},
    mux_metadata::shell::ShellSnapshot,
};
use serde_json::json;
use std::{path::Path, sync::Arc};
use tokio::sync::{Mutex, OnceCell};
use zeroize::Zeroizing;

const BUSY: Problem = Problem::new(409, "A terminal operation is already in progress");
const REFUSED: Problem = Problem::new(
    409,
    "This saved local shell cannot be started while its launch or recovery is held",
);
const HELD: Problem = Problem::new(
    503,
    "Shell launch is unconfirmed. Inspect the terminal and recovery status before retrying",
);

#[derive(Default)]
pub(super) struct Shells {
    setup: TmuxSessionSetup,
    writer: Mutex<()>,
    metadata: OnceCell<Mutex<metadata::PublicationQueue>>,
}

pub(in crate::office_http) enum ShellRoute {
    Open(String),
    Recover(String),
}

impl ShellRoute {
    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if method != Method::POST {
            return None;
        }
        if let Some(id) = route_id(uri, SHELL_RECOVER_SUFFIX) {
            return Some(Self::Recover(id.to_owned()));
        }
        route_id(uri, SHELL_SUFFIX).map(|id| Self::Open(id.to_owned()))
    }
}

struct Plan {
    session: String,
    socket: String,
    name: String,
    workspace: String,
    metadata: Arc<ShellSnapshot>,
    target: ShellTarget,
    command: ShellCommand,
    recipe: [u8; 32],
    prepared: Prepared,
    mark: Mark,
}

impl Office {
    pub(super) async fn shell_request(
        self: &Arc<Self>,
        route: ShellRoute,
        same_origin: bool,
        token: Option<&str>,
    ) -> Result<Reply, Problem> {
        if !same_origin {
            return Err(Problem::ORIGIN);
        }
        self.require_mux_owner(token).await?;
        let id = match &route {
            ShellRoute::Open(id) | ShellRoute::Recover(id) => session_id(id)?,
        };
        let office = self.clone();
        let token = token.map(|token| Zeroizing::new(token.to_owned()));
        // Keep the original launch and settlement together even if HTTP disconnects.
        tokio::spawn(async move {
            office
                .shell_operation(route, id, token.as_ref().map(|token| token.as_str()))
                .await
        })
        .await
        .map_err(|_| HELD)?
    }

    async fn shell_operation(
        &self,
        route: ShellRoute,
        id: String,
        token: Option<&str>,
    ) -> Result<Reply, Problem> {
        let _writer = self.terminals.shells.writer.try_lock().map_err(|_| BUSY)?;
        let _input = self.input_owner.begin_input(&id).ok_or(BUSY)?;
        if std::env::var_os("REVERIE_WORKER_SOCKET").is_some_and(|socket| !socket.is_empty()) {
            return Err(REFUSED);
        }
        match route {
            ShellRoute::Open(_) => self.open_saved_shell(id, token).await,
            ShellRoute::Recover(_) => self.recover_shell(&id, token).await,
        }
    }

    async fn open_saved_shell(&self, id: String, token: Option<&str>) -> Result<Reply, Problem> {
        let name = mux_name(&id).ok_or(REFUSED)?;
        let socket = office_socket_name();
        let (saved, metadata, workspace) = self.shell_snapshot(&id, &name).await?;
        let target = inspect_shell(&socket, &name, metadata.pid())
            .await
            .ok_or(CHANGED)?;
        if let ShellTarget::Running(pane) = &target {
            let selected = self.recovery_selection(&id).await?;
            let fresh = self.confirm_recovery_pane(&id, &selected, token).await?;
            if fresh.as_ref().is_some_and(|live| live.pane == *pane) {
                return Ok(json_reply(200, &json!({})));
            }
            return Err(CHANGED);
        }
        if self
            .metadata_queue()
            .await?
            .lock()
            .await
            .queue
            .failure()
            .is_some()
        {
            return Err(HELD);
        }
        let program = Program::installed().await.ok_or(REFUSED)?;
        let history = saved.history();
        let recipe = fingerprint(
            &json!({
                "sessionId":id,"socket":socket,"muxName":name,"command":program.argv(),
                "cwd":workspace,"history":history,"respawn":matches!(target, ShellTarget::Dead(_))
            })
            .to_string(),
        );
        let prepared = saved.prepare(recipe).map_err(|_| REFUSED)?;
        let mark = prepared
            .intent()
            .mark(&socket, &name, &workspace, metadata.pid())
            .map_err(|_| REFUSED)?;
        let launch = ShellLaunch {
            socket: &socket,
            name: &name,
            session: &id,
            workspace: &workspace,
            history,
            mark: &mark,
        };
        let command =
            ShellCommand::prepare(&self.terminals.shells.setup, launch, &program, &target)
                .await
                .ok_or(REFUSED)?;
        let plan = Plan {
            session: id,
            socket,
            name,
            workspace,
            metadata: Arc::new(metadata),
            target,
            command,
            recipe,
            prepared,
            mark,
        };
        self.require_mux_owner(token).await?;
        let claim = self
            .terminals
            .recovery
            .lock()
            .await
            .panes
            .begin_launch(&plan.session)
            .ok_or(BUSY)?;
        let result = self.run_shell(plan, &claim, token).await;
        self.terminals
            .recovery
            .lock()
            .await
            .panes
            .release_launch(&claim);
        result.map(|()| json_reply(200, &json!({})))
    }

    async fn shell_snapshot(
        &self,
        id: &str,
        name: &str,
    ) -> Result<(SavedShell, ShellSnapshot, String), Problem> {
        let id = id.to_owned();
        let name = name.to_owned();
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                let prepare = || {
                    owner.check(root).map_err(|_| HELD)?;
                    let saved = SavedShell::read(root, &id)
                        .map_err(|_| REFUSED)?
                        .ok_or(NOT_FOUND)?;
                    let metadata = ShellSnapshot::read(root, &id, &name, saved.owner())
                        .map_err(|_| CHANGED)?;
                    let workspace = shell_workspace(saved.workspace()).ok_or(REFUSED)?;
                    Ok((saved, metadata, workspace))
                };
                Ok(prepare())
            })
            .await
            .map_err(|_| HELD)?
    }

    async fn run_shell(
        &self,
        plan: Plan,
        claim: &PaneMutation,
        token: Option<&str>,
    ) -> Result<(), Problem> {
        let mut publication = Publication::standalone_shell();
        publication.prepare(plan.recipe).map_err(|_| HELD)?;
        let Plan {
            command,
            target,
            socket,
            name,
            metadata,
            session,
            workspace,
            recipe,
            prepared,
            mark,
        } = plan;
        let (intent, mut publication) = self.record_launch(prepared, publication).await?;
        let checked = self
            .admit_shell(&socket, &name, &target, &metadata, &intent, token)
            .await;
        let issued = if checked.is_ok() {
            let recovery = self.terminals.recovery.lock().await;
            let current = recovery.panes.owns_launch(claim);
            if publication.claim(current).is_ok() && publication.require_claimed(recipe).is_ok() {
                command.start()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(issued) = issued {
            match issued.outcome().await {
                InputOutcome::Applied => {}
                InputOutcome::Refused => return self.cancel_shell(intent, CHANGED).await,
                InputOutcome::Unconfirmed => return Err(HELD),
            }
        } else {
            return self
                .cancel_shell(intent, checked.err().unwrap_or(CHANGED))
                .await;
        }
        let (pid, pane, _) = published_shell(&socket, &name)
            .await
            .filter(|(_, pane, observed)| mark == *observed && target.matches_started(pane))
            .ok_or(HELD)?;
        self.require_mux_owner(token).await.map_err(|_| HELD)?;
        let scope = Published {
            session,
            workspace,
            metadata,
            intent,
            pid,
            socket,
            name,
            pane,
            mark,
        };
        self.publish_shell(scope, claim, token).await
    }

    async fn record_launch(
        &self,
        prepared: Prepared,
        mut publication: Publication,
    ) -> Result<(Arc<LaunchIntent>, Publication), Problem> {
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                let admission = publication
                    .admit_writer(true, owner.check(root).is_ok())
                    .map_err(|_| ())?;
                let intent = prepared
                    .publish(root, || owner.check(root).is_ok())
                    .map_err(|_| ())?;
                admission.committed();
                publication.acknowledge(true).map_err(|_| ())?;
                Ok((Arc::new(intent), publication))
            })
            .await
            .map_err(|_| HELD)
    }

    async fn admit_shell(
        &self,
        socket: &str,
        name: &str,
        target: &ShellTarget,
        metadata: &Arc<ShellSnapshot>,
        intent: &Arc<LaunchIntent>,
        token: Option<&str>,
    ) -> Result<(), Problem> {
        if inspect_shell(socket, name, metadata.pid()).await.as_ref() != Some(target) {
            return Err(CHANGED);
        }
        let intent = intent.clone();
        let owner = self.input_owner.clone();
        let metadata = metadata.clone();
        let admitted = self
            .reader
            .read_from(move |root| {
                Ok(owner.check(root).is_ok() && intent.current(root) && metadata.current(root))
            })
            .await
            .map_err(|_| HELD)?;
        if !admitted {
            return Err(CHANGED);
        }
        self.require_mux_owner(token).await
    }

    async fn cancel_shell(
        &self,
        intent: Arc<LaunchIntent>,
        refusal: Problem,
    ) -> Result<(), Problem> {
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                intent
                    .cancel(root, || owner.check(root).is_ok())
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| HELD)?;
        Err(refusal)
    }

    async fn publish_shell(
        &self,
        scope: Published,
        claim: &PaneMutation,
        token: Option<&str>,
    ) -> Result<(), Problem> {
        let binding = self.write_shell_metadata(&scope, token).await?;
        if binding.pid != scope.pid || binding.mux_name != scope.name || !scope.still_live().await {
            return Err(HELD);
        }
        let Published { intent, pane, .. } = scope;
        self.require_mux_owner(token).await.map_err(|_| HELD)?;
        if !self
            .terminals
            .recovery
            .lock()
            .await
            .panes
            .publish_launch(claim, binding, pane)
        {
            return Err(HELD);
        }
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                intent
                    .finish(root, || owner.check(root).is_ok())
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| HELD)
    }
}

struct Published {
    session: String,
    workspace: String,
    metadata: Arc<ShellSnapshot>,
    intent: Arc<LaunchIntent>,
    pid: i32,
    socket: String,
    name: String,
    pane: RegisteredPane,
    mark: Mark,
}

impl Published {
    async fn still_live(&self) -> bool {
        published_shell(&self.socket, &self.name)
            .await
            .is_some_and(|(pid, pane, mark)| {
                pid == self.pid && pane == self.pane && mark == self.mark
            })
    }
}

fn mux_name(id: &str) -> Option<String> {
    let name = format!("reverie-{}", id.get(..id.len().min(8))?);
    local_name_fragment(&name)?;
    Some(name)
}

fn shell_workspace(path: &str) -> Option<String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    let workspace = std::fs::canonicalize(path).ok()?;
    workspace.is_dir().then_some(())?;
    workspace.into_os_string().into_string().ok()
}
