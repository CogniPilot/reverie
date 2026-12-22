//! Durable acknowledgments and handoff intent for an already-issued target.
use super::{
    INVALID, Marker, PlanCompanyPublication, READY_CHANGED, Result, child, decode, encode, is_text,
    matches_phase, object, string, value,
};
use crate::plan_move_handoffs::submission_digest;
use reverie_contracts::{
    js_json::{Object, Value},
    plan_move_transition::{CursorPublication, checkpoint},
};
use reverie_core::plan_move::MAX_JOURNAL_BYTES;

const INCOMPLETE: &str = "The target publication is incomplete";
const INVALID_HANDOFF: &str = "The original handoff changed";

pub struct TargetCompletion {
    cursor: Object,
    company: PlanCompanyPublication,
    handoff: RecordedHandoff,
}

enum RecordedHandoff {
    None,
    Issued,
    Submitted,
}

pub enum Handoff {
    Unissued(HandoffSubmission),
    Issued,
    Submitted,
}

pub struct HandoffSubmission {
    cursor: Object,
    prompt: String,
    digest: String,
}

pub struct IssuedHandoff(HandoffSubmission);

impl TargetCompletion {
    pub fn open(wire: &str) -> Result<Self> {
        let Value::Object(cursor) = decode(wire, MAX_JOURNAL_BYTES as usize)? else {
            return Err(INVALID);
        };
        let company = PlanCompanyPublication::from_cursor(&cursor)?;
        if company.marker == Marker::Absent
            || !is_text(child(&cursor, "sourceStop")?, "phase", "closed")
            || (cursor.get("sourceReader").is_some()
                && !is_text(child(&cursor, "sourceReader")?, "phase", "closed"))
        {
            return Err(INCOMPLETE);
        }
        let handoff = checked_handoff(&cursor)?;
        Ok(Self {
            cursor,
            company,
            handoff,
        })
    }

    pub fn already_ready(&self) -> bool {
        self.company.work_phase("ready")
    }

    pub fn needs_company_ready(&self, actual: Option<&str>) -> Result<bool> {
        match actual {
            Some(wire) => self.company.needs_ready(wire),
            None => Ok(false),
        }
    }

    pub fn require_company_ready(&self, actual: Option<&str>) -> Result<()> {
        let actual = decode(actual.ok_or(READY_CHANGED)?, MAX_JOURNAL_BYTES as usize)?;
        if !self.already_ready() || !matches_phase(&self.company.target, &actual, "ready") {
            return Err(READY_CHANGED);
        }
        Ok(())
    }

    pub fn pending_company_ack(&self) -> bool {
        self.company.marker == Marker::Issued
    }

    pub fn acknowledge_company(&mut self) -> Result<CursorPublication> {
        if !self.pending_company_ack() {
            return Err(INCOMPLETE);
        }
        let mut marker = child(&self.cursor, "companyPublication")?.clone();
        marker.set("phase", string("published"));
        self.company.marker = Marker::Published;
        Ok(checkpoint(&mut self.cursor, "companyPublication", marker))
    }

    pub fn record_ready(&mut self) -> Result<CursorPublication> {
        if self.company.marker != Marker::Published || !self.company.work_phase("provider-issued") {
            return Err(INCOMPLETE);
        }
        let mut work = child(&self.cursor, "work")?.clone();
        work.set("phase", string("ready"));
        self.company.target = Value::Object(work.clone());
        Ok(checkpoint(&mut self.cursor, "work", work))
    }

    pub fn has_handoff(&self) -> bool {
        !matches!(self.handoff, RecordedHandoff::None)
    }

    /// Admit inspection of the already-published target while it is still
    /// waiting for its composer. A handoff or ready claim ends this scope.
    pub(super) fn require_held_claude(&self, company: &str, saved: &str) -> Result<()> {
        if self.has_handoff() || self.company.marker != Marker::Published {
            return Err(INCOMPLETE);
        }
        self.company.require_held_claude(company, saved)
    }

    pub fn handoff(self) -> Result<Handoff> {
        match self.handoff {
            RecordedHandoff::Submitted => return Ok(Handoff::Submitted),
            RecordedHandoff::Issued => return Ok(Handoff::Issued),
            RecordedHandoff::None => (),
        }
        if !self.already_ready() || self.pending_company_ack() {
            return Err(INCOMPLETE);
        }
        let text = handoff_text(&self.cursor)?;
        let prompt = encode(&Value::String(text.to_vec()));
        let digest = submission_digest(text);
        Ok(Handoff::Unissued(HandoffSubmission {
            cursor: self.cursor,
            prompt,
            digest,
        }))
    }
}

impl HandoffSubmission {
    pub fn issue(mut self) -> (CursorPublication, IssuedHandoff) {
        let marker = self.marker("issued");
        let publication = checkpoint(&mut self.cursor, "handoff", marker);
        (publication, IssuedHandoff(self))
    }

    fn marker(&self, phase: &str) -> Object {
        let mut marker = Object::default();
        marker.set("phase", string(phase));
        marker.set("digest", string(&self.digest));
        marker
    }
}

impl IssuedHandoff {
    pub fn prompt_wire(&self) -> String {
        self.0.prompt.clone()
    }

    pub fn submitted(mut self) -> CursorPublication {
        let marker = self.0.marker("submitted");
        checkpoint(&mut self.0.cursor, "handoff", marker)
    }
}

fn checked_handoff(cursor: &Object) -> Result<RecordedHandoff> {
    let Some(marker) = cursor.get("handoff") else {
        return Ok(RecordedHandoff::None);
    };
    let marker = object(Some(marker)).ok_or(INVALID_HANDOFF)?;
    let digest = submission_digest(handoff_text(cursor)?);
    if !is_text(child(cursor, "work")?, "phase", "ready")
        || !is_text(child(cursor, "companyPublication")?, "phase", "published")
        || !is_text(marker, "digest", &digest)
    {
        return Err(INVALID_HANDOFF);
    }
    match (
        is_text(marker, "phase", "submitted"),
        is_text(marker, "phase", "issued"),
    ) {
        (true, false) => Ok(RecordedHandoff::Submitted),
        (false, true) => Ok(RecordedHandoff::Issued),
        _ => Err(INVALID_HANDOFF),
    }
}

fn handoff_text(cursor: &Object) -> Result<&[u16]> {
    let Value::String(text) = value(child(cursor, "seed")?, "handoff")? else {
        return Err(INVALID_HANDOFF);
    };
    Ok(text)
}
