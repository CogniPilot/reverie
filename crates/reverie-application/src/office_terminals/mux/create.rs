//! Create under a registry claim before and after the caller's provider dispatch admission.
use super::{DOCKER_PANE, Mux, Registry, end, new_record};
use crate::office_terminals::effects::SESSION_SETUP;
use reverie_contracts::{
    js_json::Value,
    terminal_lane_v1::{Document, LaunchCreated, Mutation, Outcome, PanePid, Refusal, Reply, Text},
};
use reverie_host::tmux_launch::{PaneCreation, PaneLaunch, RespawnPane};
use std::{collections::BTreeMap, num::NonZeroU64};

impl Mux {
    pub(super) fn discard_placeholder(&self, pane: Option<RespawnPane>) {
        let Some(pane) = pane else {
            return;
        };
        let _runtime = self.0.runtime.enter();
        if let Some(issued) = pane.start_discard(self.0.host.socket_name()) {
            self.0.runtime.spawn(issued.outcome());
        }
    }

    pub(super) async fn create_placeholder(
        &self,
        mutation: &Mutation,
        limit: NonZeroU64,
        environment: BTreeMap<String, String>,
    ) -> Result<Outcome, Refusal> {
        let fragment: String = mutation.session_id.as_str().chars().take(8).collect();
        let socket = self.0.host.socket_name();
        let prepared = SESSION_SETUP
            .prepare(
                socket,
                format!("reverie-{fragment}"),
                limit,
                environment.into_iter().collect(),
            )
            .await
            .ok_or(Refusal::INVALID)?;
        let started = {
            let mut registry = self.registry();
            registry.sessions.begin_setup(mutation)?;
            prepared.start()
        };
        let Some(started) = started else {
            return Ok(Outcome::Done(false));
        };
        let Some(pane) = started.pane().await else {
            return Ok(Outcome::Done(false));
        };
        self.registry().sessions.prepared(mutation, pane)?;
        Ok(Outcome::Done(true))
    }

    pub(super) async fn launch_created(&self, request: LaunchCreated) -> Result<Outcome, Refusal> {
        let (Text::Inline(program), Text::Inline(row)) = (request.program, request.row) else {
            return Err(Refusal::INVALID);
        };
        let mut row = new_record(&Document::parse(row).ok_or(Refusal::INVALID)?)?;
        if row.get(DOCKER_PANE).is_some() {
            let key = row.text(DOCKER_PANE).ok_or(Refusal::INVALID)?;
            if end::inner(&row).is_none()
                || !program.contains(&format!("REVERIE_DOCKER_PANE_KEY={key}"))
            {
                return Err(Refusal::INVALID);
            }
        }
        let launch = PaneLaunch {
            program,
            boxed: request.boxed,
            only_if_dead: false,
            environment: request.environment.into_iter().collect(),
        };
        let socket = self.0.host.socket_name();
        let issued = {
            let mut registry = self.registry();
            let pane = registry.sessions.begin_create(&request.mutation, &row)?;
            PaneCreation::start(socket, pane, launch)
        };
        let Some(issued) = issued else {
            return Ok(Outcome::Done(false));
        };
        let Some(pid) = issued.pid(socket).await.and_then(PanePid::try_new) else {
            return Ok(Outcome::Done(false));
        };
        row.set("pid", Some(Value::Number(f64::from(pid.get()))));
        row.set("createdAt", Some(Value::Number(self.0.host.now())));
        self.registry()
            .sessions
            .observe_create(&request.mutation, row)?;
        Ok(Outcome::Done(true))
    }
}

pub(super) fn publish(registry: &mut Registry, mutation: &Mutation) -> Result<Reply, Refusal> {
    let registration = registry.sessions.publish_create(mutation)?;
    if let Some(name) = registry
        .sessions
        .get(&registration.session_id)
        .and_then(|row| row.record.text("muxName"))
    {
        registry.exits.clear(&name);
    }
    Ok(Reply::MuxRegistered { registration })
}
