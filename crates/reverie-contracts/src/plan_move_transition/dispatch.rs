//! Derive a paid launch intent from the exact prepared target.
use super::{
    CursorPublication, INVALID, Object, Result, Value, checkpoint, company_target_projection,
    cursor_wire, entry,
    evidence::{required, string, valid_digest},
    fields_equal, object, phase, require, require_company_target, same, same_object, text,
};
use reverie_core::ids::{ContainerId, NativeOperationId, ProfileSessionId};

const UNREADY: &str = "The original target is not ready for dispatch";
const ALREADY_ISSUED: &str = "The original paid intent already exists";
const NOT_ABSENT: &str = "The original target is not positively provider-absent";
const CHANGED: &str = "The original paid target changed";

pub struct DispatchPreparation {
    cursor: Object,
}

pub struct IssuedDispatch {
    cursor: Object,
    publication: CursorPublication,
    company_digest: String,
}

impl DispatchPreparation {
    pub fn parse(wire: &str) -> Result<Self> {
        let cursor = object(wire)?;
        require(cursor.get("paidDispatch").is_none(), ALREADY_ISSUED)?;
        require(
            cursor.get("version") == Some(&Value::Number(1.0))
                && text(&cursor, "purpose") == "docker-plan-replacement-v1"
                && NativeOperationId::parse(&text(&cursor, "epoch")).is_ok(),
            INVALID,
        )?;
        require(
            phase(required(&cursor, "sourceStop")?) == "closed"
                && phase(required(&cursor, "sourceReader")?) == "closed"
                && phase(required(&cursor, "work")?) == "identity-ready"
                && cursor.get("material").is_some()
                && cursor.get("companyPublication").is_none(),
            UNREADY,
        )?;
        check_target(&cursor)?;
        Ok(Self { cursor })
    }

    pub fn issue(self, observation: &str) -> Result<IssuedDispatch> {
        let seen = object(observation).map_err(|_| NOT_ABSENT)?;
        let mut cursor = self.cursor;
        let mut work = required(&cursor, "work")?.clone();
        require(
            text(&seen, "state") == "running"
                && entry(&seen, "provider")?
                    .is_some_and(|provider| text(provider, "kind") == "absent")
                && same(seen.get("original"), work.get("destination")),
            NOT_ABSENT,
        )?;
        let receipt = receipt(&cursor, &work)?;
        let before = cursor_wire(&cursor);
        work.set("phase", string("provider-issued"));
        let template = required(required(&cursor, "seed")?, "target")?
            .get("templateDigest")
            .ok_or(CHANGED)?;
        let (_, company_digest) = company_target_projection(&work, template).ok_or(CHANGED)?;
        cursor.set("work", Value::Object(work));
        cursor.set("paidDispatch", Value::Object(receipt));
        let after = cursor_wire(&cursor);
        Ok(IssuedDispatch {
            cursor,
            publication: CursorPublication { before, after },
            company_digest,
        })
    }
}

impl IssuedDispatch {
    pub fn publication(&self) -> &CursorPublication {
        &self.publication
    }

    pub fn company_intent(&self) -> CursorPublication {
        checkpoint(
            &mut self.cursor.clone(),
            "companyPublication",
            self.company_receipt("issued"),
        )
    }

    pub fn company_publication(&self) -> CursorPublication {
        let mut cursor = self.cursor.clone();
        cursor.set(
            "companyPublication",
            Value::Object(self.company_receipt("issued")),
        );
        checkpoint(
            &mut cursor,
            "companyPublication",
            self.company_receipt("published"),
        )
    }

    pub fn launch_work(&self) -> Result<String> {
        Ok(cursor_wire(required(&self.cursor, "work")?))
    }

    fn company_receipt(&self, phase: &str) -> Object {
        let mut receipt = Object::default();
        receipt.set("phase", string(phase));
        receipt.set("digest", string(&self.company_digest));
        receipt
    }
}

impl CursorPublication {
    pub fn require_dispatch_ack(&self, saved: &str) -> Result<()> {
        require(
            same_object(&object(&self.after)?, &object(saved)?, &[]),
            CHANGED,
        )
    }
}

fn check_target(cursor: &Object) -> Result<()> {
    let seed = required(cursor, "seed")?;
    let target = required(seed, "target")?;
    let source = required(seed, "source")?;
    let original = required(source, "binding")?;
    let source_record = required(source, "record")?;
    let work = required(cursor, "work")?;
    let request = required(work, "request")?;
    let destination = required(work, "destination")?;
    require_company_target(source_record, original, target, work)?;
    require(
        work.get("version") == Some(&Value::Number(3.0))
            && text(work, "purpose") == "docker-employee-plan-replacement-v3"
            && fields_equal(request, original, &["containerId", "imageId"])
            && same(work.get("workerImage"), target.get("workerImage"))
            && same(work.get("original"), source_record.get("destination"))
            && valid_digest(&text(work, "sourceDigest"))
            && valid_digest(&text(target, "templateDigest")),
        CHANGED,
    )?;
    require(
        NativeOperationId::parse(&text(request, "operationId")).is_ok()
            && ProfileSessionId::parse(&text(request, "sessionId")).is_ok()
            && ContainerId::parse(&text(destination, "containerId")).is_ok(),
        INVALID,
    )
}

fn receipt(cursor: &Object, work: &Object) -> Result<Object> {
    let mut receipt = Object::default();
    receipt.set("phase", string("issued"));
    receipt.set("epoch", string(&text(cursor, "epoch")));
    let request = required(work, "request")?;
    for key in ["operationId", "sessionId"] {
        receipt.set(key, string(&text(request, key)));
    }
    receipt.set(
        "containerId",
        string(&text(required(work, "destination")?, "containerId")),
    );
    receipt.set("recipeDigest", string(&text(work, "sourceDigest")));
    Ok(receipt)
}
