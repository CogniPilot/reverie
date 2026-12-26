//! Tmux environment effects under the original pane mutation.
use super::{super::sessions::Session, Mux};
use reverie_contracts::{
    js_json::Value,
    terminal_lane_v1::{Effect, Mutation, Outcome, Refusal, Text},
};
use reverie_host::tmux_launch::RespawnPane;

impl Mux {
    pub(super) async fn complete_launch_setup(&self, effect: Effect) -> Result<Outcome, Refusal> {
        match effect {
            Effect::LaunchCreated(request) => self.launch_created(request).await,
            Effect::SetEnvironment {
                name,
                key,
                value,
                mutation: Some(mutation),
            } => {
                self.set_launch_environment(&mutation, &name, &key, value.as_ref())
                    .await
            }
            _ => Err(Refusal::INVALID),
        }
    }

    async fn set_launch_environment(
        &self,
        mutation: &Mutation,
        name: &str,
        key: &str,
        value: Option<&Text>,
    ) -> Result<Outcome, Refusal> {
        let value = match value {
            Some(Text::Inline(value)) => Some(value.as_str()),
            None => None,
            _ => return Err(Refusal::INVALID),
        };
        let socket = self.0.host.socket_name();
        let (prepared, original) = {
            let mut registry = self.registry();
            match registry.sessions.placeholder(mutation) {
                Ok(pane) if pane.name() == name => {
                    (pane.start_environment(socket, key, value), None)
                }
                Ok(_) => return Err(Refusal::INVALID),
                Err(_) => (None, Some(registry.sessions.mutation_target(mutation)?)),
            }
        };
        let issued = if let Some(original) = original {
            if original.record.text("muxName").as_deref() != Some(name) {
                return Err(Refusal::INVALID);
            }
            let Some(pane) = observe_launch_pane(socket, &original, false).await? else {
                return Ok(Outcome::Done(false));
            };
            let registry = self.registry();
            if registry.sessions.mutation_target(mutation)?.registration != original.registration {
                return Err(Refusal::REPLACED);
            }
            pane.start_environment(socket, key, value)
        } else {
            prepared
        };
        match issued {
            Some(issued) => Ok(Outcome::Done(issued.confirmed().await)),
            None => Ok(Outcome::Done(false)),
        }
    }
}

pub(super) async fn observe_launch_pane(
    socket: &str,
    original: &Session,
    only_if_dead: bool,
) -> Result<Option<RespawnPane>, Refusal> {
    let name = original.record.text("muxName").ok_or(Refusal::REPLACED)?;
    let Some(Value::Number(pid)) = original.record.get("pid") else {
        return Err(Refusal::REPLACED);
    };
    if !(2.0..=f64::from(i32::MAX)).contains(pid) || pid.fract() != 0.0 {
        return Err(Refusal::REPLACED);
    }
    Ok(RespawnPane::observe(socket, &name, *pid as i32, only_if_dead).await)
}
