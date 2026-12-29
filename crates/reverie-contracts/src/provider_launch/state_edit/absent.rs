//! The Company service still verifies the ongoing retirement and Engine
//! observation. Its proof can clear only the view of that absent laptop.
use super::{
    InvalidLaunchHistory, LaunchHistory, Members, Object, STATE_KEY, Value, assemble, js_json,
    project_sessions, require, text, units,
};
use crate::provider_launch::Transport;

pub struct AbsentLaptop<'a> {
    pub session: &'a [u16],
    pub employee: &'a [u16],
    pub owner: Option<&'a [u16]>,
    pub containers: &'a [String],
}

impl LaunchHistory {
    pub fn can_clear_absent(&self, id: &[u16], owner: Option<&[u16]>, boxed: bool) -> bool {
        if !self.observed() {
            return false;
        }
        let Some(Value::Object(row)) = self.rows.get_units(id) else {
            return !self.contains(id);
        };
        units(row, "owner") == owner
            && match text(row, "transport").as_deref().and_then(Transport::parse) {
                Some(Transport::Docker) => true,
                Some(Transport::LocalMux | Transport::LocalPty) => boxed,
                _ => false,
            }
    }
}

impl AbsentLaptop<'_> {
    fn matches(&self, view: &Object) -> bool {
        let Some(Value::Object(continuation)) = view.get("continuation") else {
            return false;
        };
        text(view, "hostId").as_deref() == Some("boxed-runtime")
            && text(view, "engine").as_deref() == Some("docker")
            && view.get("owned") == Some(&Value::Bool(false))
            && units(continuation, "employeeId") == Some(self.employee)
            && text(view, "containerName").is_some_and(|id| self.containers.contains(&id))
    }

    fn cleared(
        &self,
        mut row: Object,
        history: &LaunchHistory,
    ) -> Result<String, InvalidLaunchHistory> {
        require(units(&row, "id") == Some(self.session) && units(&row, "owner") == self.owner)?;
        require(
            !row.get("remote").is_some_and(js_json::truthy)
                && row.get("nativePlanRetiredBy").is_none(),
        )?;
        let boxed = match row.remove_named("docker") {
            Some(Value::Object(view)) => {
                require(self.matches(&view))?;
                for key in [
                    "providerDispatchHeld",
                    "terminalInputHeld",
                    "viewerInputHeld",
                ] {
                    row.remove_named(key);
                }
                true
            }
            None => {
                require(history.contains(self.session))?;
                require(
                    !["providerDispatchHeld", "terminalInputHeld"]
                        .iter()
                        .any(|key| row.get(key).is_some_and(js_json::truthy)),
                )?;
                false
            }
            _ => return Err(InvalidLaunchHistory),
        };
        require(history.can_clear_absent(self.session, self.owner, boxed))?;
        row.set("status", Value::String("stopped".encode_utf16().collect()));
        row.set("pid", Value::Null);
        let mut wire = String::new();
        js_json::stringify(&Value::Object(row), &mut wire);
        Ok(wire)
    }
}

pub fn clear_absent(
    base: &str,
    target: &AbsentLaptop<'_>,
    original: Option<&str>,
) -> Result<(String, String), InvalidLaunchHistory> {
    require(!target.employee.is_empty() && !target.containers.is_empty())?;
    let state = Members::read(base)?;
    let mut history = LaunchHistory::from_json(state.named(STATE_KEY)?)?;
    require(history.row_json(target.session).as_deref() == original)?;
    let all = state.named("sessions")?.ok_or(InvalidLaunchHistory)?;
    let wire = Members::read(all)?
        .member(target.session)?
        .ok_or(InvalidLaunchHistory)?;
    let Value::Object(row) = js_json::parse(wire, 128).map_err(|_| InvalidLaunchHistory)? else {
        return Err(InvalidLaunchHistory);
    };
    let saved = target.cleared(row, &history)?;
    let sessions = project_sessions(&state, target.session, &saved, None)?;
    history.remove_row(target.session);
    Ok((assemble(state, Some(sessions), history)?, saved))
}
