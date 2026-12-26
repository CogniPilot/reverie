//! Replacement-laptop receipts before identity installation and provider launch.
use super::{
    CursorPublication, INVALID, Object, Result, Value, WorkPhase, checkpoint,
    company::require_target_assignment,
    entry,
    evidence::{required, string, valid_digest},
    fields_equal, object, phase, require, same, same_object, text,
};
use crate::docker_worker_selection::digest_value;
use reverie_core::ids::{ContainerId, NativeOperationId, ProfileSessionId};

const CHANGED: &str = "The original target work changed";
const POOL: &str = "The original shared pool is unconfirmed";
const START: &str = "The original target START is unconfirmed";
const RESOURCE: &str = "The original resource enforcement is unconfirmed";

pub struct Provisioning {
    pub(super) cursor: Object,
    phase: WorkPhase,
}

pub struct TargetObservation {
    original: Object,
    running: bool,
    resources: Option<Value>,
}

impl Provisioning {
    pub fn open(wire: &str) -> Result<Self> {
        let cursor = object(wire)?;
        let work = required(&cursor, "work")?;
        let phase = WorkPhase::read(work)?;
        check_scope(&cursor, work, phase)?;
        Ok(Self { cursor, phase })
    }

    pub fn phase(&self) -> WorkPhase {
        self.phase
    }

    /// An installed helper can publish several checked task receipts in one call.
    /// The phase, identities, fingerprints and all outer journal fields stay exact.
    pub fn refresh_helpers(&mut self, wire: &str) -> Result<()> {
        let next = object(wire)?;
        require(
            same_object(&self.cursor, &next, &["work"])
                && same_object(
                    required(&self.cursor, "work")?,
                    required(&next, "work")?,
                    &["tasks", "ephemeralRestoration"],
                ),
            CHANGED,
        )?;
        self.cursor = next;
        Ok(())
    }

    pub fn issue_pool(&mut self) -> Result<CursorPublication> {
        require(self.phase < WorkPhase::PoolIssued, CHANGED)?;
        self.advance(WorkPhase::PoolIssued, None)
    }

    pub fn confirm_pool(&mut self, observed: &str) -> Result<CursorPublication> {
        let pool = object(observed).map_err(|_| POOL)?;
        let work = required(&self.cursor, "work")?;
        let expected = required(work, "policy")?.get("pool").ok_or(POOL)?;
        require(
            self.phase == WorkPhase::PoolIssued
                && ContainerId::parse(&text(&pool, "containerId")).is_ok()
                && !text(&pool, "cgroupParent").is_empty()
                && valid_digest(&text(&pool, "physicalDigest"))
                && text(&pool, "policyDigest") == digest_value(expected),
            POOL,
        )?;
        self.advance(WorkPhase::PoolReady, Some(("pool", Value::Object(pool))))
    }

    pub fn issue_destination(&mut self) -> Result<CursorPublication> {
        require(self.phase == WorkPhase::PoolReady, CHANGED)?;
        self.advance(WorkPhase::DestinationIssued, None)
    }

    pub fn observe_target(&self, wire: &str, missing: &'static str) -> Result<TargetObservation> {
        let observation = object(wire).map_err(|_| missing)?;
        let original = required(&observation, "original")?.clone();
        let running = match text(&observation, "state").as_str() {
            "running" => true,
            "stopped" => false,
            _ => return Err(missing),
        };
        self.require_target(&original)?;
        Ok(TargetObservation {
            original,
            running,
            resources: observation.get("resources").cloned(),
        })
    }

    pub fn confirm_destination(&mut self, seen: &TargetObservation) -> Result<CursorPublication> {
        require(self.phase == WorkPhase::DestinationIssued, CHANGED)?;
        self.require_target(&seen.original)?;
        self.advance(
            WorkPhase::DestinationReady,
            Some(("destination", Value::Object(seen.original.clone()))),
        )
    }

    pub fn issue_start(&mut self, seen: &TargetObservation) -> Result<CursorPublication> {
        require(self.phase == WorkPhase::DestinationReady, CHANGED)?;
        self.require_target(&seen.original)?;
        require(!seen.running, "The original target START was not issued")?;
        self.advance(WorkPhase::StartIssued, None)
    }

    pub fn require_running(&self, seen: &TargetObservation) -> Result<()> {
        self.require_target(&seen.original)?;
        require(seen.running, START)
    }

    pub fn confirm_running(&mut self, seen: &TargetObservation) -> Result<CursorPublication> {
        require(self.phase == WorkPhase::StartIssued, CHANGED)?;
        self.require_running(seen)?;
        self.advance(WorkPhase::ContainerRunning, None)
    }

    pub fn issue_resources(&mut self) -> Result<CursorPublication> {
        require(self.phase == WorkPhase::ContainerRunning, CHANGED)?;
        self.advance(WorkPhase::ResourcesIssued, None)
    }

    pub fn require_resources(&self, seen: &TargetObservation) -> Result<()> {
        self.check_resources(seen, RESOURCE)
    }

    pub fn confirm_resources(&mut self, seen: &TargetObservation) -> Result<CursorPublication> {
        require(self.phase == WorkPhase::ResourcesIssued, CHANGED)?;
        self.check_resources(seen, "The original resource helper is unconfirmed")?;
        self.advance(WorkPhase::ResourcesReady, None)
    }

    fn check_resources(&self, seen: &TargetObservation, missing: &'static str) -> Result<()> {
        self.require_target(&seen.original)?;
        let policy = required(&self.cursor, "work")?.get("policy");
        require(
            seen.running && same(seen.resources.as_ref(), policy),
            missing,
        )
    }

    fn require_target(&self, original: &Object) -> Result<()> {
        let work = required(&self.cursor, "work")?;
        let source = required(work, "original")?;
        let request = required(work, "request")?;
        let image = required(work, "workerImage")?;
        require(
            ContainerId::parse(&text(original, "containerId")).is_ok()
                && original.get("containerId") != source.get("containerId")
                && same(original.get("imageId"), image.get("imageId"))
                && same(original.get("employeeId"), work.get("employeeId"))
                && same(original.get("sessionId"), request.get("sessionId"))
                && fields_equal(original, source, &["deployment"])
                && entry(work, "destination")?
                    .is_none_or(|saved| same_object(saved, original, &[])),
            CHANGED,
        )
    }

    pub(super) fn advance(
        &mut self,
        phase: WorkPhase,
        evidence: Option<(&str, Value)>,
    ) -> Result<CursorPublication> {
        let mut work = required(&self.cursor, "work")?.clone();
        work.set("phase", string(phase.as_str()));
        if let Some((name, value)) = evidence {
            require(
                work.get(name)
                    .is_none_or(|saved| same(Some(saved), Some(&value))),
                CHANGED,
            )?;
            work.set(name, value);
        }
        self.phase = phase;
        Ok(checkpoint(&mut self.cursor, "work", work))
    }
}

fn check_scope(cursor: &Object, work: &Object, stage: WorkPhase) -> Result<()> {
    require(
        cursor.get("version") == Some(&Value::Number(1.0))
            && text(cursor, "purpose") == "docker-plan-replacement-v1"
            && NativeOperationId::parse(&text(cursor, "epoch")).is_ok()
            && phase(required(cursor, "sourceStop")?) == "closed"
            && cursor.get("paidDispatch").is_none()
            && cursor.get("companyPublication").is_none()
            && cursor.get("handoff").is_none()
            && stage <= WorkPhase::IdentityReady,
        INVALID,
    )?;
    let seed = required(cursor, "seed")?;
    let target = required(seed, "target")?;
    let source = required(seed, "source")?;
    let source_record = required(source, "record")?;
    let binding = required(source, "binding")?;
    let request = required(work, "request")?;
    require_target_assignment(source_record, target, work)?;
    require(
        work.get("version") == Some(&Value::Number(3.0))
            && text(work, "purpose") == "docker-employee-plan-replacement-v3"
            && fields_equal(request, binding, &["containerId", "imageId"])
            && same(work.get("original"), source_record.get("destination"))
            && same(work.get("workerImage"), target.get("workerImage"))
            && NativeOperationId::parse(&text(request, "operationId")).is_ok()
            && ProfileSessionId::parse(&text(request, "sessionId")).is_ok()
            && entry(work, "policy")?.is_some()
            && (stage < WorkPhase::PoolReady || entry(work, "pool")?.is_some())
            && (stage < WorkPhase::DestinationReady || entry(work, "destination")?.is_some()),
        CHANGED,
    )
}
