use super::{Record, Sessions};
use reverie_contracts::{
    js_json::{Object, Value},
    terminal_api::ProviderHookBinding,
    terminal_lane_v1::{Refusal, Registration, RequestId},
};
use reverie_store::mux_metadata::SavedPaneBinding;

pub(in crate::office_terminals) const FIELD: &str = "localProviderHooks";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Observation {
    ticket: RequestId,
    evidence: Option<ProviderHookBinding>,
}

impl Sessions {
    pub(in crate::office_terminals) fn begin_local_hook_observation(
        &mut self,
        registration: &Registration,
    ) -> Result<(RequestId, SavedPaneBinding), Refusal> {
        if self.mutating(&registration.session_id) {
            return Err(Refusal::REPLACED);
        }
        let serial = self.serial.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
        let ticket = RequestId::try_new(serial).ok_or(Refusal::UNAVAILABLE)?;
        let (_, session) = self.admitted(registration)?;
        let binding = local_binding(&session.record).ok_or(Refusal::REPLACED)?;
        session.local_hooks = Some(Observation {
            ticket,
            evidence: None,
        });
        self.serial = serial;
        Ok((ticket, binding))
    }

    pub(in crate::office_terminals) fn finish_local_hook_observation(
        &mut self,
        registration: &Registration,
        ticket: RequestId,
        evidence: Option<ProviderHookBinding>,
    ) -> Result<Option<RequestId>, Refusal> {
        let (_, session) = self.admitted(registration)?;
        let observation = session
            .local_hooks
            .as_mut()
            .filter(|observation| observation.ticket == ticket)
            .ok_or(Refusal::REPLACED)?;
        observation.evidence = evidence;
        let ready = observation.evidence.is_some();
        if !ready {
            session.local_hooks = None;
        }
        Ok(ready.then_some(ticket))
    }

    pub(in crate::office_terminals) fn publish_local_hooks(
        &mut self,
        registration: &Registration,
        ticket: RequestId,
    ) -> Result<bool, Refusal> {
        let (_, session) = self.admitted(registration)?;
        let observation = session
            .local_hooks
            .as_mut()
            .filter(|observation| observation.ticket == ticket)
            .and_then(|observation| observation.evidence.take())
            .ok_or(Refusal::REPLACED)?;
        session.local_hooks = None;
        let mut value = Object::default();
        for (key, value_text) in [
            ("pane", observation.pane()),
            ("generation", observation.generation()),
        ] {
            value.insert(super::units(key), Value::String(super::units(value_text)));
        }
        session.record.set(FIELD, Some(Value::Object(value)));
        Ok(true)
    }

    pub(in crate::office_terminals) fn clear_local_hooks(
        &mut self,
        registration: &Registration,
    ) -> Result<bool, Refusal> {
        let (_, session) = self.admitted(registration)?;
        session.local_hooks = None;
        let changed = session.record.get(FIELD).is_some();
        session.record.delete(FIELD);
        Ok(changed)
    }
}

fn local_binding(record: &Record) -> Option<SavedPaneBinding> {
    if !matches!(record.get("docker"), None | Some(Value::Null)) {
        return None;
    }
    let binding = SavedPaneBinding::from_fields(|field| record.get(field))?;
    let expected = Value::Number(f64::from(binding.pid));
    (!binding.remote && record.get("pid") == Some(&expected)).then_some(binding)
}
