//! What a write may change in the retained hires and hire requests: the console's one-way startup
//! journal and approval links. Every write is checked, whatever it set out to change.
use super::{
    Refusal,
    check::same,
    rows::{Hire, Request, first_by_id, truthy},
};
use reverie_contracts::js_json::{self, Object, Value};
use std::collections::{HashMap, HashSet};

type Requests<'r, 'a> = HashMap<&'r [u16], &'r Request<'a>>;
type Hires<'r, 'a> = HashMap<&'r [u16], &'r Hire<'a>>;

fn conflict(message: &str) -> Refusal {
    Refusal::new(409, message)
}

pub(super) fn validate(previous: &Object, next: &Object) -> Result<(), Refusal> {
    let (old_hires, new_hires) = (Hire::all(previous), Hire::all(next));
    let (old_requests, new_requests) = (Request::all(previous), Request::all(next));
    let old_hire = first_by_id(&old_hires, |hire| hire.id);
    let new_hire = first_by_id(&new_hires, |hire| hire.id);
    let old_request = first_by_id(&old_requests, |request| request.id);
    let new_request = first_by_id(&new_requests, |request| request.id);
    retained_hires(&old_hires, &new_hires, &old_hire)?;
    for request in &old_requests {
        retained_request(request, new_request.get(request.id).copied())?;
    }
    new_links(&new_requests, &old_request, &new_hire)?;
    for hire in &new_hires {
        requested_hire(hire, &new_request)?;
    }
    Ok(())
}

fn retained_hires(
    old: &[Hire<'_>],
    new: &[Hire<'_>],
    old_hire: &Hires<'_, '_>,
) -> Result<(), Refusal> {
    let mut ids = HashSet::new();
    for hire in new {
        if !ids.insert(hire.id) {
            return Err(conflict("Duplicate hire operation"));
        }
        match old_hire.get(hire.id) {
            None if same(hire.phase, "prepared") || same(hire.phase, "not-issued") => {}
            None => return Err(conflict("A hire must begin before launch dispatch")),
            Some(old) if rebound(old, hire) || !advances(old, hire) => {
                return Err(conflict(
                    "Invalid retained hire startup transition or binding change",
                ));
            }
            Some(_) => {}
        }
    }
    if old.iter().any(|hire| !ids.contains(hire.id)) {
        return Err(conflict("Retained hire history cannot be removed"));
    }
    Ok(())
}

fn rebound(old: &Hire<'_>, hire: &Hire<'_>) -> bool {
    (same(old.status, "retired") && !same(hire.status, "retired"))
        || old.employee != hire.employee
        || old.session != hire.session
        || old.owner != hire.owner
        || old.request != hire.request
        || old.template != hire.template
        || old.by != hire.by
        || old.hired_at != hire.hired_at
        || old.reason != hire.reason
}

/// The startup journal only moves forward, and never to or from the legacy phase.
fn advances(old: &Hire<'_>, hire: &Hire<'_>) -> bool {
    let allowed: &[&str] = match String::from_utf16_lossy(old.phase).as_str() {
        "legacy" => &["legacy"],
        "prepared" => &["prepared", "issued", "not-issued"],
        "issued" => &["issued", "launch-returned", "recovery-required"],
        "launch-returned" => &["launch-returned"],
        "recovery-required" => &["recovery-required"],
        "not-issued" => &["not-issued"],
        _ => &[],
    };
    allowed.iter().any(|phase| same(hire.phase, phase))
        && (old.legacy() || (!hire.legacy() && old.generation == hire.generation))
}

fn fields(value: &Value) -> String {
    let mut text = String::new();
    js_json::stringify(value, &mut text);
    text
}

fn retained_request(request: &Request<'_>, current: Option<&Request<'_>>) -> Result<(), Refusal> {
    let kept = current.filter(|current| {
        current.owner == request.owner
            && current.requested_by == request.requested_by
            && current.template == request.template
            && current.digest == request.digest
            && fields(current.fields) == fields(request.fields)
    });
    let Some(current) = kept else {
        return Err(conflict(
            "Hire request identity and approved fields cannot be rewritten",
        ));
    };
    let hire = truthy(request.hire);
    if hire.is_none() && request.reservation.is_none() {
        return Ok(());
    }
    let relinked = hire.is_some_and(|hire| current.hire != Some(hire));
    let released = request.reservation.as_ref().is_some_and(|reserved| {
        current.reservation.as_ref().is_none_or(|now| {
            now.at != reserved.at || (reserved.session.is_some() && now.session != reserved.session)
        })
    });
    if relinked || released || current.status_in(&["pending", "declined", "withdrawn"]) {
        return Err(conflict(
            "A linked hire approval cannot be cleared or replayed",
        ));
    }
    Ok(())
}

fn new_links(
    requests: &[Request<'_>],
    old_request: &Requests<'_, '_>,
    new_hire: &Hires<'_, '_>,
) -> Result<(), Refusal> {
    let mut ids = HashSet::new();
    for request in requests {
        if !ids.insert(request.id) {
            return Err(conflict("Duplicate hire request identity"));
        }
        let old = old_request.get(request.id).copied();
        let first_reserved = request
            .reservation
            .as_ref()
            .filter(|_| old.is_none_or(|old| old.reservation.is_none()));
        if first_reserved.is_some_and(|reserved| {
            reserved.session.is_some() || !same(request.status, "approving")
        }) {
            return Err(conflict(
                "A creation reservation must begin issued without an invented session identity",
            ));
        }
        let Some(hire) = truthy(request.hire) else {
            continue;
        };
        if old.is_some_and(|old| old.hire == Some(hire)) {
            continue;
        }
        if !links(request, new_hire.get(hire).copied()) {
            return Err(conflict(
                "A new hire approval link must match its reserved session, owner, template and request",
            ));
        }
    }
    Ok(())
}

fn links(request: &Request<'_>, hire: Option<&Hire<'_>>) -> bool {
    let bound = request
        .reservation
        .as_ref()
        .and_then(|reserved| reserved.session);
    let (Some(session), Some(hire)) = (bound, hire) else {
        return false;
    };
    hire.request == Some(request.id)
        && hire.owner == request.owner
        && hire.session == session
        && hire.template == request.template
        && same(hire.by, "owner")
        && request.status_in(&["approving", "approved"])
}

fn requested_hire(hire: &Hire<'_>, new_request: &Requests<'_, '_>) -> Result<(), Refusal> {
    let Some(id) = truthy(hire.request).filter(|_| !hire.legacy()) else {
        return Ok(());
    };
    let matched = new_request.get(id).is_some_and(|request| {
        let bound = request
            .reservation
            .as_ref()
            .and_then(|reserved| reserved.session);
        request.hire == Some(hire.id)
            && request.owner == hire.owner
            && bound == Some(hire.session)
            && request.template == hire.template
    });
    if matched {
        Ok(())
    } else {
        Err(conflict(
            "A retained requested hire must match its exact approval reservation",
        ))
    }
}
