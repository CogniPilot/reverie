//! Prepare an exact cursor edit for the original read-only helper.
use super::{
    CursorPublication, INVALID, Result, checkpoint, entry,
    evidence::{init, init_value, required, string, valid_digest},
    object, phase, require, source_reader, text,
};
use crate::{
    docker_worker_selection::digest_value,
    js_json::{Object, Value},
    plan_move_status::valid_id,
    worker_image_switch::WorkerImageId,
};
use reverie_core::{ids::ContainerId, plan_move::source::Init};

const MISMATCH: &str = "DOCKER_PLAN_SOURCE_HOLDER_CURSOR_MISMATCH";
const KEY: &str = "sourceReader";

#[derive(Clone)]
pub enum ReaderState {
    Missing,
    CreateIssued(Option<ContainerId>),
    Created(ContainerId),
    StartIssued(ContainerId),
    Running(ContainerId, Init),
    CloseIssued(ContainerId, Init),
    Closed(ContainerId, Option<Init>, String),
}

pub struct ReaderJournal {
    cursor: Object,
    base: Object,
    name: String,
    state: ReaderState,
}

impl ReaderJournal {
    pub fn parse(cursor: &str, box_id: &str, config: &str) -> Result<Self> {
        let cursor = object(cursor)?;
        let seed = required(&cursor, "seed")?;
        let stop = required(&cursor, "sourceStop")?;
        require(
            phase(stop) == "closed",
            "DOCKER_PLAN_SOURCE_HOLDER_SOURCE_NOT_CLOSED",
        )?;
        let config = object(config)?;
        require_configuration(seed, stop, &config, box_id)?;
        let holder = Holder::new(seed, box_id, config)?;
        let state = entry(&cursor, KEY)?
            .map(|receipt| holder.read(receipt))
            .transpose()?
            .unwrap_or(ReaderState::Missing);
        let base = holder.receipt();
        Ok(Self {
            cursor,
            base,
            name: holder.name,
            state,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn state(&self) -> &ReaderState {
        &self.state
    }

    pub fn publish(&mut self, state: ReaderState) -> Result<CursorPublication> {
        let receipt = state.receipt(self.base.clone())?;
        source_reader(entry(&self.cursor, KEY)?, Some(&receipt))?;
        let result = checkpoint(&mut self.cursor, KEY, receipt);
        self.state = state;
        Ok(result)
    }
}

/// Bind a verified reader configuration to the exact source before admitting
/// the first create. The stored configuration digest fences later effects.
fn require_configuration(
    seed: &Object,
    stop: &Object,
    config: &Object,
    box_id: &str,
) -> Result<()> {
    let source = required(seed, "source")?;
    let record = required(source, "record")?;
    let original = text(required(source, "binding")?, "containerId");
    let destination = required(record, "destination")?;
    let home = text(required(destination, "home")?, "source");
    let image = required(required(seed, "target")?, "workerImage")?;
    let labels = required(config, "Labels")?;
    let manifest = text(image, "clientManifestDigest");
    require(
        ContainerId::parse(&original).is_ok()
            && text(stop, "sourceContainerId") == original
            && text(destination, "containerId") == original
            && valid_digest(&manifest)
            && text(config, "Image") == text(image, "imageId"),
        MISMATCH,
    )?;
    for (label, value) in [
        ("reverie.box.plan-source.box", box_id),
        ("reverie.box.plan-source.move", &text(seed, "moveId")),
        (
            "reverie.box.plan-source.employee",
            &text(record, "employeeId"),
        ),
        ("reverie.box.plan-source.container", &original),
        ("org.reverie.worker-client.manifest", &manifest),
    ] {
        require(!value.is_empty() && text(labels, label) == value, MISMATCH)?;
    }
    let mount = home_mount(config)?;
    require(!home.is_empty() && text(mount, "Source") == home, MISMATCH)
}

fn home_mount(config: &Object) -> Result<&Object> {
    let Some(Value::Array(mounts)) = required(config, "HostConfig")?.get("Mounts") else {
        return Err(MISMATCH);
    };
    match mounts.first() {
        Some(Value::Object(home)) if text(home, "Target") == "/home/agent" => Ok(home),
        _ => Err(MISMATCH),
    }
}

struct Holder {
    name: String,
    image: String,
    configuration: String,
}

impl Holder {
    fn new(seed: &Object, box_id: &str, config: Object) -> Result<Self> {
        let move_id = text(seed, "moveId");
        require(valid_id(&move_id) && valid_digest(box_id), MISMATCH)?;
        let worker_image = required(required(seed, "target")?, "workerImage")?;
        let image = text(worker_image, "imageId");
        require(WorkerImageId::parse(&image).is_ok(), MISMATCH)?;
        let digest = digest_value(&Value::Object(seed.clone()));
        let scope = Value::Array(
            [box_id, "plan-source-reader", &move_id, &digest]
                .map(string)
                .into(),
        );
        Ok(Self {
            name: format!("reverie-boxed-{}", digest_value(&scope)),
            image,
            configuration: digest_value(&Value::Object(config)),
        })
    }

    fn read(&self, row: &Object) -> Result<ReaderState> {
        require(
            text(row, "name") == self.name
                && text(row, "imageId") == self.image
                && text(row, "configurationDigest") == self.configuration
                && row.get("version") == Some(&Value::Number(1.0))
                && text(row, "purpose") == "docker-plan-source-reader-v1",
            MISMATCH,
        )?;
        ReaderState::read(row)
    }

    fn receipt(&self) -> Object {
        let mut row = Object::default();
        row.set("version", Value::Number(1.0));
        row.set("purpose", string("docker-plan-source-reader-v1"));
        row.set("name", string(&self.name));
        row.set("imageId", string(&self.image));
        row.set("configurationDigest", string(&self.configuration));
        row
    }
}

impl ReaderState {
    fn read(row: &Object) -> Result<Self> {
        let id = || ContainerId::parse(&text(row, "containerId")).map_err(|_| MISMATCH);
        let init = || init(required(row, "init")?);
        match phase(row).as_str() {
            "create-issued" => Ok(Self::CreateIssued(
                row.get("containerId").map(|_| id()).transpose()?,
            )),
            "created" => Ok(Self::Created(id()?)),
            "start-issued" => Ok(Self::StartIssued(id()?)),
            "running" => Ok(Self::Running(id()?, init()?)),
            "close-issued" => Ok(Self::CloseIssued(id()?, init()?)),
            "closed" => {
                let digest = text(row, "terminalStateDigest");
                require(valid_digest(&digest), MISMATCH)?;
                Ok(Self::Closed(
                    id()?,
                    entry(row, "init")?.map(super::evidence::init).transpose()?,
                    digest,
                ))
            }
            _ => Err(MISMATCH),
        }
    }

    fn receipt(&self, mut row: Object) -> Result<Object> {
        let (phase, id, init) = match self {
            Self::Missing => return Err(INVALID),
            Self::CreateIssued(id) => ("create-issued", id.as_ref(), None),
            Self::Created(id) => ("created", Some(id), None),
            Self::StartIssued(id) => ("start-issued", Some(id), None),
            Self::Running(id, init) => ("running", Some(id), Some(init)),
            Self::CloseIssued(id, init) => ("close-issued", Some(id), Some(init)),
            Self::Closed(id, init, digest) => {
                row.set("terminalStateDigest", string(digest));
                ("closed", Some(id), init.as_ref())
            }
        };
        row.set("phase", string(phase));
        if let Some(id) = id {
            row.set("containerId", string(id.as_str()));
        }
        if let Some(init) = init {
            row.set("init", init_value(Some(init)));
        }
        Ok(row)
    }
}
