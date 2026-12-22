//! Signed boxed workers can inspect and set only their own timed phone choice.
use super::{Reply, Scope, denied, unavailable};
use crate::{office_http::json_reply, owner_identity::now_ms};
use reverie_core::office_access::employee::Caller;
use reverie_store::{
    chat_audit,
    phone_modes::{self, Mode, Status, valid_duration},
};
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Input {
    mode: Mode,
    duration_ms: f64,
}

impl Input {
    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        let input: Self = serde_json::from_slice(bytes).ok()?;
        valid_duration(input.duration_ms).then_some(input)
    }
}

pub(super) fn status(root: &Path, worker: &Caller) -> Reply {
    phone_modes::read_status(root, worker.employee(), now_ms() as f64)
        .map_or_else(|_| unavailable(), view)
}

fn view(status: Status) -> Reply {
    json_reply(200, &json!({"success":true,"data":{"alertMode":status}}))
}

impl Scope<'_> {
    pub(super) fn set_phone_mode(&self, input: Input) -> Reply {
        let Some((provider, Some(actor))) = self.observe(|pane| self.caller(pane)) else {
            return if self.current() {
                super::super::reconnecting()
            } else {
                denied()
            };
        };
        let root = &self.runtime.root;
        let at = now_ms();
        let audit = json!({
            "at":at, "action":"alert-mode-request",
            "sessionId":actor.session(), "employeeId":actor.employee(),
            "mode":input.mode, "durationMs":input.duration_ms,
        });
        let audit_file = root.join("chatrooms.json.audit.jsonl");
        if chat_audit::append(&audit_file, &audit.to_string()).is_err() {
            return unavailable();
        }
        let mut changed = false;
        let result = phone_modes::set_employee_lease(
            root,
            actor.employee(),
            input.mode,
            input.duration_ms,
            at as f64,
            || {
                changed = !self.same_live_provider(&provider);
                !changed
            },
        );
        match result {
            Ok(status) => {
                let audit = json!({
                    "at":now_ms(), "action":"alert-mode-changed",
                    "sessionId":actor.session(), "employeeId":actor.employee(),
                    "mode":input.mode, "status":status,
                });
                let _ = chat_audit::append(&audit_file, &audit.to_string());
                view(status)
            }
            Err(_) if changed => json_reply(
                409,
                &json!({
                    "success":false, "error":"The employee binding changed. Read the current phone mode."
                }),
            ),
            Err(_) => unavailable(),
        }
    }
}
