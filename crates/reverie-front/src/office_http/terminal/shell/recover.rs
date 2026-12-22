//! Recover only the pane proven by the saved launch. This path issues no tmux mutation.
use super::{
    BUSY, CHANGED, HELD, LaunchIntent, Office, Problem, Published, REFUSED, Reply, ShellSnapshot,
    json_reply, mux_name, office_socket_name, published_shell, shell_workspace,
};
use reverie_contracts::terminal_api::ShellRecovery;
use serde_json::json;
use std::{path::Path, sync::Arc};

struct PendingShell {
    intent: Arc<LaunchIntent>,
    metadata: Arc<ShellSnapshot>,
    workspace: String,
}

impl PendingShell {
    fn read(root: &Path, id: &str, name: &str) -> Result<Option<Self>, Problem> {
        let Some(intent) = LaunchIntent::read(root, id).map_err(|_| REFUSED)? else {
            return Ok(None);
        };
        let saved = intent.scope();
        let metadata = ShellSnapshot::read(root, id, name, saved.owner()).map_err(|_| CHANGED)?;
        let workspace = shell_workspace(saved.workspace()).ok_or(REFUSED)?;
        Ok(Some(Self {
            intent: Arc::new(intent),
            metadata: Arc::new(metadata),
            workspace,
        }))
    }

    async fn observe(self, id: &str, socket: String, name: String) -> Result<Published, Problem> {
        let (pid, pane, mark) = published_shell(&socket, &name).await.ok_or(CHANGED)?;
        if !matches!(self.metadata.pid(), Some(saved) if saved == pid)
            && self.metadata.pid() != mark.previous_pid()
        {
            return Err(CHANGED);
        }
        let expected = self
            .intent
            .mark(&socket, &name, &self.workspace, mark.previous_pid())
            .map_err(|_| CHANGED)?;
        if mark != expected {
            return Err(CHANGED);
        }
        Ok(Published {
            session: id.to_owned(),
            workspace: self.workspace,
            metadata: self.metadata,
            intent: self.intent,
            pid,
            socket,
            name,
            pane,
            mark,
        })
    }
}

impl Office {
    pub(super) async fn recover_shell(
        &self,
        id: &str,
        token: Option<&str>,
    ) -> Result<Reply, Problem> {
        let name = mux_name(id).ok_or(REFUSED)?;
        let socket = office_socket_name();
        let pending = self.pending_shell(id, &name).await?;
        let Some(pending) = pending else {
            return self.already_registered(id, token).await;
        };
        let scope = pending.observe(id, socket, name).await?;
        self.require_mux_owner(token).await?;
        let claim = self
            .terminals
            .recovery
            .lock()
            .await
            .panes
            .begin_launch(id)
            .ok_or(BUSY)?;
        let result = self.publish_shell(scope, &claim, token).await;
        self.terminals
            .recovery
            .lock()
            .await
            .panes
            .release_launch(&claim);
        result.map(|()| reply(id, ShellRecovery::Recovered))
    }

    async fn pending_shell(&self, id: &str, name: &str) -> Result<Option<PendingShell>, Problem> {
        let id = id.to_owned();
        let name = name.to_owned();
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                Ok(PendingShell::read(root, &id, &name))
            })
            .await
            .map_err(|_| HELD)?
    }

    async fn already_registered(&self, id: &str, token: Option<&str>) -> Result<Reply, Problem> {
        let selected = self.recovery_selection(id).await?;
        if selected
            .mode()
            .is_none_or(|mode| !mode.iter().copied().eq("shell".encode_utf16()))
            || !selected.launch_clear()
            || self
                .confirm_recovery_pane(id, &selected, token)
                .await?
                .is_none()
        {
            return Err(CHANGED);
        }
        Ok(reply(id, ShellRecovery::AlreadyRegistered))
    }
}

fn reply(id: &str, state: ShellRecovery) -> Reply {
    json_reply(
        200,
        &json!({"success":true,"data":{"sessionId":id,"state":state}}),
    )
}
