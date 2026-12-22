//! Admit the original target's installed account and conversation evidence.
use super::{
    CursorPublication, Object, Result, Value, WorkPhase, entry,
    evidence::{required, valid_digest},
    items, object, phase, require, same_object, text, validate_objects,
};
use crate::{
    docker_worker_selection::digest_value,
    plan_install_receipt::{Mode, Receipt, Scope},
};
use reverie_core::ids::ContainerId;

const UNCONFIRMED: &str = "The original target install is unconfirmed";
const MATERIAL_CHANGED: &str = "The installed original material changed";
const READER_CHANGED: &str = "The original source reader did not close";

pub struct IdentityInstallation {
    target: super::Provisioning,
    scope: Scope,
    auth_digest: String,
    context_digest: String,
}

impl IdentityInstallation {
    pub fn open(wire: &str) -> Result<Self> {
        let target = super::Provisioning::open(wire)?;
        require(
            matches!(
                target.phase(),
                WorkPhase::ResourcesReady | WorkPhase::IdentityIssued | WorkPhase::IdentityReady
            ),
            UNCONFIRMED,
        )?;
        let scope = Scope::from_work(required(&target.cursor, "work")?).ok_or(UNCONFIRMED)?;
        let material = required(&target.cursor, "material")?;
        let context = material.get("context").ok_or(MATERIAL_CHANGED)?;
        let auth_digest = text(material, "authDigest");
        require(valid_digest(&auth_digest), MATERIAL_CHANGED)?;
        require(
            entry(&target.cursor, "sourceReader")?.is_some(),
            READER_CHANGED,
        )?;
        let context_digest = digest_value(context);
        Ok(Self {
            target,
            scope,
            auth_digest,
            context_digest,
        })
    }

    pub fn phase(&self) -> WorkPhase {
        self.target.phase()
    }

    pub fn reader_closed(&self) -> Result<bool> {
        Ok(phase(required(&self.target.cursor, "sourceReader")?) == "closed")
    }

    pub fn issue(&mut self) -> Result<CursorPublication> {
        require(self.phase() == WorkPhase::ResourcesReady, UNCONFIRMED)?;
        let work = required(&self.target.cursor, "work")?;
        require(identity_task(work)?.is_none(), UNCONFIRMED)?;
        self.target.advance(WorkPhase::IdentityIssued, None)
    }

    pub fn install_receipt(&mut self, cursor: &str, wire: &str) -> Result<CursorPublication> {
        require(self.phase() == WorkPhase::IdentityIssued, UNCONFIRMED)?;
        self.target.refresh_helpers(cursor)?;
        self.require_receipt(wire)?;
        self.target.advance(WorkPhase::IdentityReady, None)
    }

    pub fn accept_reader_close(&mut self, wire: &str) -> Result<()> {
        let next = object(wire)?;
        require(
            self.phase() == WorkPhase::IdentityReady
                && same_object(&self.target.cursor, &next, &["sourceReader"])
                && phase(required(&next, "sourceReader")?) == "closed",
            READER_CHANGED,
        )?;
        validate_objects(&self.target.cursor, &next)?;
        self.target.cursor = next;
        Ok(())
    }

    pub fn require_receipt(&self, wire: &str) -> Result<()> {
        let receipt = Receipt::read(wire, Mode::Initial).ok_or(UNCONFIRMED)?;
        require(
            receipt.matches_scope(&self.scope)
                && receipt.matches_auth(&self.auth_digest)
                && receipt.context_input_digest == self.context_digest,
            MATERIAL_CHANGED,
        )?;
        let work = required(&self.target.cursor, "work")?;
        let task = identity_task(work)?.ok_or(UNCONFIRMED)?;
        let image = required(work, "workerImage")?;
        let original = required(work, "original")?;
        let helper = text(task, "containerId");
        require(
            phase(task) == "completed"
                && text(task, "imageId") == text(image, "imageId")
                && ContainerId::parse(&helper).is_ok()
                && helper != receipt.container_id
                && helper != text(original, "containerId")
                && receipt
                    .digest()
                    .is_some_and(|digest| digest == text(task, "resultDigest")),
            UNCONFIRMED,
        )
    }

    pub fn confirm_observation(&self, cursor: &str, receipt: &str) -> Result<()> {
        require(self.phase() == WorkPhase::IdentityReady, UNCONFIRMED)?;
        self.require_current(cursor)?;
        self.require_receipt(receipt)
    }

    pub fn require_current(&self, cursor: &str) -> Result<()> {
        require(
            same_object(&self.target.cursor, &object(cursor)?, &[]),
            UNCONFIRMED,
        )
    }
}

fn identity_task(work: &Object) -> Result<Option<&Object>> {
    let mut identity = None;
    for task in items(work, "tasks")? {
        let Value::Object(task) = task else {
            return Err(UNCONFIRMED);
        };
        if text(task, "role") == "identity-helper" {
            require(identity.replace(task).is_none(), UNCONFIRMED)?;
        }
    }
    Ok(identity)
}
