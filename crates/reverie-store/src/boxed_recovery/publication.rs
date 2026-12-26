//! Projection and read-back for the canonical session writer's recovery receipt.
use super::{Attempt, CHANGED, Journal, Phase, Result, need, start::Replacement};
use crate::{StoreFault, main_state};
use reverie_contracts::{
    boxed_provider::Hooks,
    js_json::{self, Object, Value},
};
use reverie_core::{ids::ProfileSessionId, session_terminal::conversation::Conversation};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) const RECEIPT_KEY: &str = "__boxedRecoveryAdoptionV1";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Offer<'a> {
    continuation: &'a str,
    original_conversation: Option<&'a str>,
    original: OriginalPane,
    replacement: &'a Replacement,
    receipt: Receipt<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OriginalPane {
    pane_id: String,
    pane_pid: i32,
    pane_start_ticks: String,
    generation: String,
}

#[derive(Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Receipt<'a> {
    conversation: &'a str,
    generation: &'a str,
    provider_binding: [u8; 32],
}

impl Attempt {
    fn receipt(&self) -> Option<Receipt<'_>> {
        let start = self.start_record()?;
        Some(Receipt {
            conversation: self.fresh_conversation().as_str(),
            generation: start.generation().as_str(),
            provider_binding: *start.provider_binding()?,
        })
    }

    fn offer(&self) -> Option<Offer<'_>> {
        if !matches!(
            self.phase,
            Phase::FreshObserved | Phase::Adopted | Phase::Finished
        ) {
            return None;
        }
        let pane = self.original_decision()?.pane()?;
        let Hooks::Generation(generation) = pane.hooks else {
            return None;
        };
        Some(Offer {
            continuation: self.original.continuation.as_str(),
            original_conversation: self
                .original
                .conversation
                .as_ref()
                .map(ProfileSessionId::as_str),
            original: OriginalPane {
                pane_id: pane.id,
                pane_pid: pane.pid,
                pane_start_ticks: pane.start_ticks,
                generation: generation.as_str().to_owned(),
            },
            replacement: self.start_record()?.replacement()?,
            receipt: self.receipt()?,
        })
    }
}

/// Observation data for the existing console's saved-session publication queue.
#[cfg(test)]
pub(super) fn adoption_offer(root: &Path, session: &ProfileSessionId) -> Result<Option<String>> {
    let attempt = Journal::new(root, session).inspect()?;
    attempt
        .as_ref()
        .and_then(Attempt::offer)
        .map(|offer| serde_json::to_string(&offer).map_err(|_| CHANGED))
        .transpose()
}

pub fn authorized_adoption_offer(
    root: &Path,
    session: &ProfileSessionId,
) -> Result<Option<String>> {
    let Some(candidate) = crate::boxed_worker::recovery_candidate(root, session)? else {
        return Ok(None);
    };
    let Some(attempt) = Journal::new(root, session).inspect()? else {
        return Ok(None);
    };
    let Some(worker) = candidate.worker().probe() else {
        return Ok(None);
    };
    if !attempt.selects(session, &worker.operation)
        || (!attempt.phase().terminal()
            && candidate.attempt().map(Attempt::fresh_conversation)
                != Some(attempt.fresh_conversation()))
    {
        return Ok(None);
    }
    attempt
        .offer()
        .filter(|offer| {
            offer.replacement.source_digest == candidate.worker().provider_source_digest()
        })
        .map(|offer| serde_json::to_string(&offer).map_err(|_| CHANGED))
        .transpose()
}

/// Build the exact change to the original saved row. Only the canonical writer applies it.
pub fn project_adoption(
    root: &Path,
    session: &ProfileSessionId,
    original: &str,
    expected: &str,
) -> Result<String> {
    let attempt = Journal::new(root, session).inspect()?.ok_or(CHANGED)?;
    let offer = attempt.offer().ok_or(CHANGED)?;
    need(
        serde_json::to_string(&offer).map_err(|_| CHANGED)? == expected,
        StoreFault::Changed,
    )?;
    let Value::Object(mut row) = js_json::parse_unique(original, 128).map_err(|_| CHANGED)? else {
        return Err(CHANGED);
    };
    need(matches_session(&row, &attempt), StoreFault::Changed)?;
    let receipt = serde_json::to_string(&offer.receipt).map_err(|_| CHANGED)?;
    let receipt = js_json::parse_unique(&receipt, 4).map_err(|_| CHANGED)?;
    let applied =
        row.get(RECEIPT_KEY) == Some(&receipt) && matches_conversation(&row, &offer.receipt);
    need(
        applied || attempt.phase == Phase::FreshObserved,
        StoreFault::Changed,
    )?;
    let chain = chain(&row)?;
    let mut conversation =
        Conversation::restore(session.as_str().encode_utf16().collect(), chain, false);
    let change = conversation.observe_recovery(
        offer.receipt.conversation.encode_utf16().collect(),
        offer
            .original_conversation
            .map(|id| id.encode_utf16().collect()),
    );
    if applied && !change.record_changed {
        return Ok(original.to_owned());
    }
    row.set(
        "claudeSessionChain",
        Value::Array(
            conversation
                .chain()
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    row.remove_named("claudeSessionIdPending");
    row.set(RECEIPT_KEY, receipt);
    let mut result = String::new();
    js_json::stringify(&Value::Object(row), &mut result);
    Ok(result)
}

/// Match an acknowledged receipt and its conversation in the on-disk main snapshot.
pub fn publication_observed(root: &Path, attempt: &Attempt) -> Result<bool> {
    Ok(main_state::sessions(root)?.is_some_and(|rows| matches_publication(&rows, attempt)))
}

pub(super) fn confirm_publication(root: &Path, attempt: &Attempt) -> Result<bool> {
    main_state::confirm_sessions(root, |rows| matches_publication(rows, attempt))
}

fn matches_publication(rows: &Object, attempt: &Attempt) -> bool {
    let Some(receipt) = attempt.receipt() else {
        return false;
    };
    let Some(Value::Object(row)) = rows.get(attempt.session.as_str()) else {
        return false;
    };
    let Some(saved) = row.get(RECEIPT_KEY) else {
        return false;
    };
    let mut wire = String::new();
    js_json::stringify(saved, &mut wire);
    matches_session(row, attempt)
        && matches_conversation(row, &receipt)
        && serde_json::from_str::<Receipt<'_>>(&wire).is_ok_and(|saved| saved == receipt)
}

fn matches_session(row: &Object, attempt: &Attempt) -> bool {
    let operation = match row.get("docker") {
        Some(Value::Object(docker)) => match docker.get("continuation") {
            Some(Value::Object(continuation)) => continuation.get("operationId"),
            _ => None,
        },
        _ => None,
    };
    text_is(row.get("id"), attempt.session.as_str())
        && text_is(operation, attempt.original.continuation.as_str())
        && row.get("owner").is_none()
        && (row.get("mode").is_none() || text_is(row.get("mode"), "claude"))
        && !text_is(row.get("status"), "stopped")
        && row
            .get("paneExit")
            .is_none_or(|value| value == &Value::Null)
}

fn matches_conversation(row: &Object, receipt: &Receipt<'_>) -> bool {
    let tail = match row.get("claudeSessionChain") {
        Some(Value::Array(chain)) => chain.last(),
        _ => None,
    };
    text_is(tail, receipt.conversation)
        && row
            .get("claudeSessionIdPending")
            .is_none_or(|value| value == &Value::Bool(false))
}

fn text_is(value: Option<&Value>, expected: &str) -> bool {
    matches!(value, Some(Value::String(text)) if text.iter().copied().eq(expected.encode_utf16()))
}

fn chain(row: &Object) -> Result<Vec<Vec<u16>>> {
    match row.get("claudeSessionChain") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) => Ok(text.clone()),
                _ => Err(CHANGED),
            })
            .collect(),
        _ => Err(CHANGED),
    }
}
