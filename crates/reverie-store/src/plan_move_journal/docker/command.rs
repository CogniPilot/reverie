use super::evidence::{has_completed_target, owned_containers, restored_source};
use super::{INVALID, Result, is_text, object, phase, require, text, units};
use crate::uuid_wire;
use reverie_contracts::{
    js_json::{Object, Value},
    plan_move_transition,
};
use reverie_core::plan_move::Phase;

pub(super) enum Command<'a> {
    Phase {
        phase: Phase,
        error: Option<&'a Value>,
        error_code: Option<&'a Value>,
    },
    Publish(&'a Object),
    Claim(&'a Value),
    Restore(&'a Object),
    AbandonAbsent(&'a Object),
    AbandonOwner {
        at: f64,
        note: Option<&'a Value>,
    },
}

impl<'a> Command<'a> {
    pub(super) fn requires_released_target(&self) -> bool {
        !matches!(
            self,
            Self::Phase {
                phase: Phase::Checking | Phase::RecoveryRequired,
                ..
            }
        )
    }

    pub(super) fn decode(command: &'a Object) -> Result<Self> {
        let kind = String::from_utf16(units(command.get("kind"), 1, 20)?).map_err(|_| INVALID)?;
        Ok(match kind.as_str() {
            "phase" => Self::decode_phase(object(command, "status").ok_or(INVALID)?)?,
            "publish" => Self::Publish(object(command, "next").ok_or(INVALID)?),
            "claim" => Self::Claim(checked_uuid(command.get("epoch"))?),
            "restore" => Self::Restore(object(command, "init").ok_or(INVALID)?),
            "abandon-absent" => {
                Self::decode_absent(object(command, "abandonment").ok_or(INVALID)?)?
            }
            "abandon-owner" => Self::AbandonOwner {
                at: stamp(command.get("at"))?,
                note: optional_text(command.get("note"), 1, 1000)?,
            },
            _ => return Err(INVALID),
        })
    }

    fn decode_phase(status: &'a Object) -> Result<Self> {
        let phase = phase(status.get("phase")).ok_or(INVALID)?;
        let error = optional_text(status.get("error"), 0, 4000)?;
        let error_code = optional_text(status.get("errorCode"), 1, 96)?;
        if let Some(code) = error_code {
            let code = String::from_utf16(units(Some(code), 1, 96)?).map_err(|_| INVALID)?;
            require(refusal_code(&code), INVALID)?;
        }
        require(
            status.len() == 1 + usize::from(error.is_some()) + usize::from(error_code.is_some()),
            INVALID,
        )?;
        Ok(Self::Phase {
            phase,
            error,
            error_code,
        })
    }

    fn decode_absent(record: &'a Object) -> Result<Self> {
        require(
            record.len() == 4
                && record.get("version") == Some(&Value::Number(1.0))
                && is_text(record, "reason", "recorded-containers-absent"),
            INVALID,
        )?;
        checked_uuid(record.get("operationId"))?;
        stamp(record.get("at"))?;
        Ok(Self::AbandonAbsent(record))
    }

    pub(super) fn apply(
        self,
        row: &mut Object,
        cursor: &Object,
        current_phase: Phase,
    ) -> Result<()> {
        match self {
            Self::Phase {
                phase,
                error,
                error_code,
            } => set_phase(row, cursor, phase, error, error_code),
            Self::Publish(next) => publish(row, cursor, next),
            Self::Claim(epoch) => claim(row, cursor, epoch),
            Self::Restore(init) => restore(row, cursor, current_phase, init),
            Self::AbandonAbsent(record) => abandon(
                row,
                record.clone(),
                None,
                "Abandoned: the Engine reported every recorded container absent",
            ),
            Self::AbandonOwner { at, note } => abandon_owner(row, cursor, at, note),
        }
    }
}

fn set_phase(
    row: &mut Object,
    cursor: &Object,
    phase: Phase,
    error: Option<&Value>,
    error_code: Option<&Value>,
) -> Result<()> {
    if phase == Phase::Completed {
        require(
            has_completed_target(cursor),
            "Docker plan completion requires its native target and published handoff",
        )?;
    }
    if phase == Phase::Failed {
        let effects = ["sourceStop", "work", "paidDispatch"]
            .iter()
            .any(|key| cursor.get(key).is_some());
        require(!effects, "Issued Docker plan work retains recovery")?;
    }
    row.set("phase", text(phase.as_str()));
    set_optional(row, "error", error);
    set_optional(row, "errorCode", error_code);
    Ok(())
}

fn publish(row: &mut Object, cursor: &Object, next: &Object) -> Result<()> {
    plan_move_transition::validate_objects(cursor, next)?;
    row.set("dockerReplacement", Value::Object(next.clone()));
    if let Some(stop) = object(next, "sourceStop") {
        row.set("sourceStopRequested", Value::Bool(true));
        if is_text(stop, "phase", "closed") {
            row.set("sourceCleanupVerified", Value::Bool(true));
        }
    }
    Ok(())
}

fn claim(row: &mut Object, cursor: &Object, epoch: &Value) -> Result<()> {
    require(
        cursor.get("paidDispatch").is_none()
            && cursor.get("companyPublication").is_none()
            && cursor.get("epoch") != Some(epoch),
        "Issued Docker provider dispatch cannot be resumed",
    )?;
    let mut next = cursor.clone();
    next.set("epoch", epoch.clone());
    row.set("dockerReplacement", Value::Object(next));
    Ok(())
}

fn restore(row: &mut Object, cursor: &Object, phase: Phase, init: &Object) -> Result<()> {
    require(
        phase == Phase::RecoveryRequired && init.len() == 2 && restored_source(cursor, init),
        "Restored source settlement requires an untouched target",
    )?;
    row.set("phase", text("failed"));
    row.set(
        "error",
        text("The original source was restored before any target work was issued"),
    );
    let mut saved = Object::default();
    for field in ["pid", "startTicks"] {
        saved.set(field, init.get(field).ok_or(INVALID)?.clone());
    }
    row.set("restoredSource", Value::Object(saved));
    Ok(())
}

fn abandon_owner(row: &mut Object, cursor: &Object, at: f64, note: Option<&Value>) -> Result<()> {
    require(
        row.get("resourceIntent").is_none(),
        "A resource transaction keeps its own recovery",
    )?;
    let mut record = Object::default();
    record.set("version", Value::Number(1.0));
    record.set("reason", text("owner-abandoned"));
    record.set("at", Value::Number(at));
    record.set("containers", Value::Object(owned_containers(cursor)?));
    abandon(
        row,
        record,
        note,
        "Abandoned by the owner. Rebuild the laptop to discard what this move left behind.",
    )
}

fn abandon(row: &mut Object, record: Object, note: Option<&Value>, default: &str) -> Result<()> {
    require(
        row.get("restoredSource").is_none(),
        "A restored source move has its own settlement",
    )?;
    row.set("phase", text("failed"));
    row.set("error", note.cloned().unwrap_or_else(|| text(default)));
    row.set("dockerAbandonment", Value::Object(record));
    Ok(())
}

fn set_optional(row: &mut Object, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        row.set(key, value.clone());
    } else {
        row.remove_named(key);
    }
}

fn optional_text(value: Option<&Value>, min: usize, max: usize) -> Result<Option<&Value>> {
    if value.is_some() {
        units(value, min, max)?;
    }
    Ok(value)
}

pub(super) fn checked_uuid(value: Option<&Value>) -> Result<&Value> {
    let id = String::from_utf16(units(value, 36, 36)?).map_err(|_| INVALID)?;
    require(uuid_wire::canonical_lower(&id), INVALID)?;
    value.ok_or(INVALID)
}

fn stamp(value: Option<&Value>) -> Result<f64> {
    match value {
        Some(Value::Number(value))
            if value.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(value) =>
        {
            Ok(*value)
        }
        _ => Err(INVALID),
    }
}

fn refusal_code(value: &str) -> bool {
    let Some(code) = value.strip_prefix("DOCKER_") else {
        return false;
    };
    let mut words = code.split('_');
    let Some(first) = words.next() else {
        return false;
    };
    if !first
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_uppercase())
        || !code_word(first)
    {
        return false;
    }
    let mut count = 0;
    for word in words {
        if !code_word(word) {
            return false;
        }
        count += 1;
    }
    (1..=11).contains(&count)
}

fn code_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}
