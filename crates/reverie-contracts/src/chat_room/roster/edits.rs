use super::{Changes, Roster, coordinator, matches_member, profile, truthy, updated};
use crate::chat_room::{
    Result, equal, flag, number, object, optional_text, put, string, text, units,
};
use crate::js_json::{Object, Value};
use reverie_core::chat_room::{self, Join, Refusal};

pub(super) fn join(
    changes: &mut Changes,
    roster: &Roster<'_>,
    id: &[u16],
    command: &Object,
) -> Result<()> {
    let options = object(command.get("options"))?;
    let now = number(command.get("now"))?;
    let polling = truthy(options.get("pollingLead"));
    let leads = text(options.get("role")).is_ok_and(|role| equal(role, "coordinator"));
    let existing = roster.position(id);
    changes.set_peers(chat_room::join(
        roster.kind,
        Join {
            member: id,
            coordinator: leads,
            existing: existing.is_some(),
            archived: roster.archived,
            member_count: roster.members.len(),
        },
    )?);
    let voice = profile::voice_option(options)?;
    if let Some(index) = existing {
        update_existing(changes.patch(index), options)?;
        if let Some(voice) = voice {
            profile::check_voice(
                voice,
                truthy(roster.members[index].get("postOnly")),
                polling,
            )?;
            profile::apply_voice(changes, roster, index, voice);
        }
        if leads {
            appoint(changes, roster, Some(id), now, polling)?;
        }
        updated(changes.patch(index), now);
        changes.selected = Some(index);
    } else {
        join_new(
            changes,
            roster,
            NewSeat {
                id,
                now,
                leads,
                polling,
                voice,
                options,
            },
        )?;
    }
    Ok(())
}

fn update_existing(patch: &mut Object, options: &Object) -> Result<()> {
    if let Some(goal) = optional_text(options.get("goal"))? {
        put(patch, "goal", units(chat_room::synopsis(goal)));
    }
    if let Some(icon) = profile::icon_option(options)? {
        put(patch, "icon", profile::removable(icon));
    }
    Ok(())
}

struct NewSeat<'a> {
    id: &'a [u16],
    now: f64,
    leads: bool,
    polling: bool,
    voice: Option<bool>,
    options: &'a Object,
}

fn join_new(changes: &mut Changes, roster: &Roster<'_>, request: NewSeat<'_>) -> Result<()> {
    let member = new_record(request.id, request.options, request.now)?;
    let index = roster.members.len();
    let mut members = roster.members.clone();
    members.push(&member);
    let joined = Roster { members, ..*roster };
    if request.voice == Some(true) {
        profile::check_voice(true, truthy(member.get("postOnly")), request.polling)?;
        profile::apply_voice(changes, &joined, index, true);
    }
    if request.leads {
        appoint(
            changes,
            &joined,
            Some(request.id),
            request.now,
            request.polling,
        )?;
    }
    changes.created = Some(member);
    changes.selected = Some(index);
    Ok(())
}

fn new_record(id: &[u16], options: &Object, now: f64) -> Result<Object> {
    let mut member = Object::default();
    put(&mut member, "sessionId", units(id));
    put(&mut member, "role", string("agent"));
    let goal = optional_text(options.get("goal"))?.unwrap_or_default();
    put(&mut member, "goal", units(chat_room::synopsis(goal)));
    if let Some(icon) = profile::icon_option(options)?.filter(|icon| !icon.is_empty()) {
        put(&mut member, "icon", units(icon));
    }
    if options
        .get("postOnly")
        .map(|value| flag(Some(value)))
        .transpose()?
        .unwrap_or_default()
    {
        put(&mut member, "postOnly", Value::Bool(true));
    }
    if let Some(agent) = optional_text(options.get("addedBy"))?.filter(|id| !id.is_empty()) {
        put(&mut member, "addedBy", units(agent));
    }
    put(&mut member, "progress", string(""));
    put(&mut member, "joinedAt", Value::Number(now));
    updated(&mut member, now);
    Ok(member)
}

pub(super) fn depart(changes: &mut Changes, roster: &Roster<'_>, id: &[u16]) {
    let keep: Vec<_> = roster
        .members
        .iter()
        .enumerate()
        .filter_map(|(index, record)| (!matches_member(record, id)).then_some(index))
        .collect();
    changes.changed = keep.len() != roster.members.len();
    changes.keep = Some(keep);
    changes.set_peers(chat_room::depart(roster.kind, id));
}

pub(super) fn replace(
    changes: &mut Changes,
    roster: &Roster<'_>,
    id: &[u16],
    command: &Object,
) -> Result<()> {
    let Some(from) = roster.position(id) else {
        return Ok(());
    };
    let successor = text(command.get("successor"))?;
    let now = number(command.get("now"))?;
    changes.set_peers(chat_room::replace(roster.kind, id, successor));
    if let Some(to) = roster.position(successor) {
        inherit(changes.patch(to), roster.members[from], roster.members[to]);
        updated(changes.patch(to), now);
        changes.keep = Some(
            (0..roster.members.len())
                .filter(|&index| index != from)
                .collect(),
        );
    } else {
        put(changes.patch(from), "sessionId", units(successor));
        updated(changes.patch(from), now);
    }
    changes.changed = true;
    Ok(())
}

fn inherit(patch: &mut Object, old: &Object, successor: &Object) {
    if coordinator(old) {
        put(patch, "role", string("coordinator"));
    }
    for field in ["goal", "progress"] {
        inherit_if_empty(patch, old, successor, field);
    }
    if !truthy(successor.get("icon")) && !truthy(successor.get("avatar")) {
        for field in ["icon", "avatar"] {
            inherit_if_empty(patch, old, successor, field);
        }
    }
    if truthy(old.get("voice")) && !truthy(successor.get("voice")) {
        put(patch, "voice", Value::Bool(true));
    }
    for field in ["notify", "away"] {
        inherit_if_empty(patch, old, successor, field);
    }
}

fn inherit_if_empty(patch: &mut Object, old: &Object, successor: &Object, field: &str) {
    if let Some(value) = old.get(field).filter(|value| truthy(Some(value)))
        && !truthy(successor.get(field))
    {
        put(patch, field, value.clone());
    }
}

pub(super) fn appoint(
    changes: &mut Changes,
    roster: &Roster<'_>,
    id: Option<&[u16]>,
    now: f64,
    polling: bool,
) -> Result<()> {
    if let Some(id) = id {
        if roster.direct {
            return Err(Refusal::DirectCoordinator.into());
        }
        if roster.position(id).is_none() {
            return Err(Refusal::CoordinatorMembership.into());
        }
        if !polling
            && roster
                .members
                .iter()
                .any(|record| matches_member(record, id) && truthy(record.get("postOnly")))
        {
            return Err(Refusal::PostOnlyCoordinator.into());
        }
    }
    for (index, record) in roster.members.iter().enumerate() {
        let assigned = id.is_some_and(|id| matches_member(record, id));
        let next = if assigned { "coordinator" } else { "agent" };
        if !text(record.get("role")).is_ok_and(|role| equal(role, next)) {
            let patch = changes.patch(index);
            updated(patch, now);
            put(patch, "role", string(next));
        }
        if assigned {
            changes.selected = Some(index);
        }
    }
    Ok(())
}
