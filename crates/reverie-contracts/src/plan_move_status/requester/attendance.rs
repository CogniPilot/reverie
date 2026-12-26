use super::{Purpose, RequesterEvidence, Subject};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub(super) enum Actor {
    Owner,
    Supervisor,
    Agent { employee_id: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attendance {
    #[serde(default)]
    on_vacation: bool,
    desired_running: Option<bool>,
}

impl Attendance {
    fn in_office(&self) -> bool {
        !self.on_vacation && self.desired_running == Some(true)
    }

    fn out_of_office(&self) -> bool {
        self.on_vacation && self.desired_running == Some(false)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPermission {
    subject: Subject,
    attendance: Attendance,
    binding_migration: bool,
    permissions: Permissions,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Permissions {
    move_own_plan: bool,
    manage_plans: bool,
    recover_employees: bool,
}

impl RequesterEvidence {
    pub fn attendance_refusal(&self, wire: &str, published: bool) -> Option<&'static str> {
        let Ok(attendance) = serde_json::from_str::<Attendance>(wire) else {
            return Some("attendance changed");
        };
        let scope = &self.capture.scope;
        let agent = matches!(scope.requester, Actor::Agent { .. });
        let returning = scope
            .choice
            .as_ref()
            .filter(|choice| choice.return_to_office == Some(true));
        if returning.is_some() && agent {
            return Some("an agent asked for a return to the office");
        }
        let choosing = scope.purpose == Purpose::Choice;
        let in_office = attendance.in_office();
        let away = attendance.out_of_office();
        let return_attendance = if published { in_office } else { away };
        if choosing && returning.is_some_and(|choice| !choice.force_busy || !return_attendance) {
            return Some("attendance changed");
        }
        if choosing
            && returning.is_none()
            && !in_office
            && (agent || scope.choice.is_some() || !away)
        {
            return Some("employee left the office");
        }
        (matches!(scope.requester, Actor::Supervisor) && !in_office)
            .then_some("supervisor switch off or employee not in office")
    }

    /// An escalation result requires a fresh grant lookup for the captured employee and choice.
    pub fn delegate_permission(&self, wire: &str) -> Option<&'static str> {
        let scope = &self.capture.scope;
        let Actor::Agent { employee_id } = &scope.requester else {
            return None;
        };
        let delegate: AgentPermission = serde_json::from_str(wire).ok()?;
        if delegate.subject.employee_id != *employee_id
            || delegate.subject.owner != scope.owner
            || !delegate.attendance.in_office()
            || delegate.binding_migration
        {
            return None;
        }
        let permissions = delegate.permissions;
        let self_move = *employee_id == scope.employee_id;
        if permissions.manage_plans
            || (self_move && permissions.move_own_plan)
            || (scope.purpose == Purpose::Original && permissions.recover_employees)
        {
            return Some("granted");
        }
        (!self_move && scope.purpose == Purpose::Choice).then_some("escalation")
    }
}
