use super::{Changes, Roster, truthy, updated};
use crate::chat_room::{Result, flag, number, object, optional_text, put, units};
use crate::js_json::{Object, Value};
use reverie_core::chat_room::{self, Refusal};

pub(super) fn status(
    changes: &mut Changes,
    roster: &Roster<'_>,
    id: &[u16],
    command: &Object,
) -> Result<()> {
    let index = roster.position(id).ok_or(Refusal::StatusMembership)?;
    let settings = object(command.get("options"))?;
    let polling = flag(command.get("pollingLead"))?;
    let now = number(command.get("now"))?;
    let patch = changes.patch(index);
    goals(patch, settings)?;
    if let Some(avatar) = optional_text(settings.get("avatar"))? {
        if !avatar.is_empty() && !chat_room::avatar_url(avatar) {
            return Err(Refusal::InvalidAvatar.into());
        }
        put(patch, "avatar", removable(avatar));
    }
    if let Some(voice) = voice_option(settings)? {
        check_voice(
            voice,
            truthy(roster.members[index].get("postOnly")),
            polling,
        )?;
        apply_voice(changes, roster, index, voice);
    }
    updated(changes.patch(index), now);
    changes.selected = Some(index);
    Ok(())
}

fn goals(patch: &mut Object, options: &Object) -> Result<()> {
    for key in ["goal", "progress", "away"] {
        if let Some(input) = optional_text(options.get(key))? {
            let value = chat_room::synopsis(input);
            let value = if key == "away" {
                away(value)
            } else {
                units(value)
            };
            put(patch, key, value);
        }
    }
    if let Some(icon) = icon_option(options)? {
        put(patch, "icon", removable(icon));
    }
    Ok(())
}

fn away(clipped: &[u16]) -> Value {
    // A trailing space may be exposed after the UTF-16 clip.
    removable(chat_room::synopsis(clipped))
}

pub(super) fn icon_option(options: &Object) -> Result<Option<&[u16]>> {
    optional_text(options.get("icon"))?
        .map(|raw| chat_room::normalize_icon(raw).ok_or(Refusal::InvalidIcon.into()))
        .transpose()
}

pub(super) fn voice_option(options: &Object) -> Result<Option<bool>> {
    Ok(options
        .get("voice")
        .map(|value| flag(Some(value)))
        .transpose()?)
}

pub(super) fn check_voice(voice: bool, post_only: bool, polling: bool) -> Result<()> {
    if voice && post_only && !polling {
        return Err(Refusal::PostOnlyVoice.into());
    }
    Ok(())
}

pub(super) fn apply_voice(changes: &mut Changes, roster: &Roster<'_>, index: usize, voice: bool) {
    if voice {
        for (other, member) in roster.members.iter().enumerate() {
            if other != index && member.get("voice").is_some() {
                put(changes.patch(other), "voice", Value::Null);
            }
        }
    }
    put(
        changes.patch(index),
        "voice",
        if voice {
            Value::Bool(true)
        } else {
            Value::Null
        },
    );
}

pub(super) fn removable(value: &[u16]) -> Value {
    if value.is_empty() {
        Value::Null
    } else {
        units(value)
    }
}
