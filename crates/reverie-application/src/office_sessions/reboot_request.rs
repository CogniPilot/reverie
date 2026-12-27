//! Manual reboot recovery. Company visibility is an observation, never a grant.
//! Keep request scope and offer identity across that external check.
use reverie_contracts::{
    js_json::{self, Object, Value},
    reboot_restore::OfferSnapshot,
};
use reverie_core::reboot_plan::{Flight, OfferStamp, Plan};
use std::collections::HashSet;

type Id = Vec<u16>;

pub struct Caller {
    pub multi_user: bool,
    pub admin: bool,
    pub username: Id,
    pub flight_owner: Option<Id>,
}

impl Caller {
    fn allows(&self, owner: Option<&[u16]>) -> bool {
        !self.multi_user
            || self.admin
            || owner.is_some_and(|id| !id.is_empty() && id == self.username)
    }
}

enum Action {
    Busy,
    List,
    Dismiss,
    Restore {
        owner: Option<Id>,
        requested: Option<HashSet<Id>>,
    },
}

impl Action {
    fn includes(&self, id: &[u16]) -> bool {
        match self {
            Self::Restore {
                requested: Some(ids),
                ..
            } => ids.contains(id),
            _ => true,
        }
    }
}

fn restore(body: &str, owner: Option<Id>) -> Option<Action> {
    let Value::Object(request) = js_json::parse_unique(body, 3).ok()? else {
        return None;
    };
    let requested = match request.get("sessionIds") {
        None if request.is_empty() => None,
        Some(Value::Array(items)) if request.len() == 1 && items.len() <= 200 => {
            let mut ids = HashSet::new();
            for item in items {
                let Value::String(id) = item else { return None };
                if id.len() > 128 {
                    return None;
                }
                ids.insert(id.clone());
            }
            Some(ids)
        }
        _ => return None,
    };
    Some(Action::Restore { owner, requested })
}

pub struct Review {
    stamp: OfferStamp,
    action: Action,
    ids: Vec<Id>,
}

pub enum Decision {
    Banner(String),
    Dismissed(usize),
    Changed,
    Busy,
    Restore {
        flight: Flight,
        entries: Vec<String>,
    },
}

impl Review {
    pub fn prepare(
        plan: &mut Plan<OfferSnapshot>,
        caller: Caller,
        operation: &str,
        body: Option<&str>,
        now: f64,
    ) -> Option<Self> {
        let action = match operation {
            "list" => Action::List,
            "dismiss" => Action::Dismiss,
            "restore" => restore(body?, caller.flight_owner.clone())?,
            _ => return None,
        };
        plan.expire(now);
        if let Action::Restore { owner, .. } = &action
            && plan.busy(owner)
        {
            return Some(Self {
                stamp: plan.stamp(),
                action: Action::Busy,
                ids: Vec::new(),
            });
        }
        let ids = plan
            .rows(matches!(action, Action::Dismiss))
            .filter(|(id, entry)| action.includes(id) && caller.allows(entry.owner()))
            .map(|(id, _)| id.clone())
            .collect();
        Some(Self {
            stamp: plan.stamp(),
            action,
            ids,
        })
    }

    pub fn ids(&self) -> &[Id] {
        &self.ids
    }

    /// Intersect in offer order so a stale, repeated or extra company result
    /// cannot select another caller's session or change restore order.
    pub fn settle(
        mut self,
        plan: &mut Plan<OfferSnapshot>,
        personal: Vec<Id>,
        now: f64,
    ) -> Decision {
        plan.expire(now);
        if !plan.matches_stamp(&self.stamp) {
            return Decision::Changed;
        }
        let allowed: HashSet<_> = personal.into_iter().collect();
        self.ids.retain(|id| allowed.contains(id));
        match self.action {
            Action::Busy => Decision::Busy,
            Action::List => banner(plan, self.ids),
            Action::Dismiss => Decision::Dismissed(plan.dismiss(self.ids).len()),
            Action::Restore { owner, .. } => {
                let Some(flight) = plan.begin_selected(owner, &self.ids) else {
                    return Decision::Busy;
                };
                let entries = plan
                    .take(&flight, self.ids, |_| true)
                    .into_iter()
                    .map(|entry| entry.wire().to_owned())
                    .collect();
                Decision::Restore { flight, entries }
            }
        }
    }
}

fn banner(plan: &Plan<OfferSnapshot>, ids: Vec<Id>) -> Decision {
    let sessions = plan
        .selected(ids)
        .map(|(_, entry)| entry.banner())
        .collect();
    let mut data = Object::default();
    data.set("sessions", Value::Array(sessions));
    data.set("scrollbackRestored", Value::Bool(false));
    let mut wire = String::new();
    js_json::stringify(&Value::Object(data), &mut wire);
    Decision::Banner(wire)
}

#[cfg(test)]
mod tests;
