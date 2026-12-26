//! Read-only image qualification shared by laptop placement and plan moves.
pub mod laptop;
pub mod probe;

use crate::plan_source_observation::INIT_LABEL;
use reverie_contracts::worker_image_switch::WorkerImageId;
use reverie_core::operations::JournalDigest;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, future::Future};

const SOURCE_UNSUPPORTED: &str = "DOCKER_CONTINUATION_SOURCE_IMAGE_UNSUPPORTED";
const IMAGE_CHANGED: &str = "DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED";
const PLAN_SOURCE_UNSUPPORTED: &str = "DOCKER_PLAN_SOURCE_IMAGE_UNSUPPORTED";
const INVALID: &str = "Invalid Docker worker image inspection";
const CLIENT_LABEL: &str = "org.reverie.worker-client.manifest";
pub const TOOLS_LABEL: &str = "org.reverie.worker-tools.manifest";
pub(crate) const PLAN_SOURCE_READ_LABEL: &str = "org.reverie.worker-plan-source-read";
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    image_id: String,
    source_image_id: String,
    client_manifest_digest: String,
    selection: Selection,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Selection {
    Current {
        source_image_ids: Vec<String>,
    },
    Plan {
        source_image_ids: Vec<String>,
    },
    RetainedPlan {
        source_image_ids: Vec<String>,
        active_image_id: String,
        recorded_source_image_id: String,
    },
    Recorded {
        require_ancestor: bool,
    },
}

/// Identifies fixed read-only Docker inspections. Asset and runtime
/// admission still belong to the original operation that selected them.
pub struct ImageQualification {
    source: WorkerImageId,
    target: WorkerImageId,
    manifest: JournalDigest,
    require_ancestor: bool,
    require_plan_source: bool,
}

#[derive(Debug)]
pub enum QualificationError<E> {
    Inspection(&'static str),
    Read(E),
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualifiedImage<'a> {
    image_id: &'a str,
    source_image_id: &'a str,
    client_manifest_digest: &'a str,
}

impl ImageQualification {
    pub fn parse(wire: &str) -> Result<Self, &'static str> {
        if wire.len() > MAX_BYTES {
            return Err(INVALID);
        }
        let input: Request = serde_json::from_str(wire).map_err(|_| INVALID)?;
        let require_ancestor = input
            .selection
            .validate(&input.source_image_id, &input.image_id)?;
        Ok(Self {
            source: WorkerImageId::parse(&input.source_image_id).map_err(|_| INVALID)?,
            target: WorkerImageId::parse(&input.image_id).map_err(|_| INVALID)?,
            manifest: JournalDigest::parse(&input.client_manifest_digest).map_err(|_| INVALID)?,
            require_ancestor,
            require_plan_source: matches!(
                input.selection,
                Selection::Plan { .. } | Selection::RetainedPlan { .. }
            ),
        })
    }

    pub async fn read<E, F>(
        &self,
        inspect: impl Fn(Vec<String>) -> F,
    ) -> Result<QualifiedImage<'_>, QualificationError<E>>
    where
        F: Future<Output = Result<String, E>>,
    {
        let source = inspect(arguments(&self.source))
            .await
            .map_err(QualificationError::Read)?;
        let source = parse_inspection(&source).map_err(QualificationError::Inspection)?;
        if source.id != self.source.as_str() {
            return Err(QualificationError::Inspection(IMAGE_CHANGED));
        }
        if self.source == self.target {
            return self
                .qualify(&source, &source)
                .map_err(QualificationError::Inspection);
        }
        let target = inspect(arguments(&self.target))
            .await
            .map_err(QualificationError::Read)?;
        let target = parse_inspection(&target).map_err(QualificationError::Inspection)?;
        self.qualify(&source, &target)
            .map_err(QualificationError::Inspection)
    }

    fn qualify(
        &self,
        source: &Inspection,
        target: &Inspection,
    ) -> Result<QualifiedImage<'_>, &'static str> {
        let client = target
            .config
            .labels
            .as_ref()
            .and_then(|labels| labels.get(CLIENT_LABEL));
        if target.id != self.target.as_str()
            || client.is_none_or(|manifest| manifest != self.manifest.as_str())
            || (self.require_ancestor && !target.root_fs.layers.starts_with(&source.root_fs.layers))
        {
            return Err(IMAGE_CHANGED);
        }
        if self.require_plan_source && !has_plan_source(target.config.labels.as_ref()) {
            return Err(PLAN_SOURCE_UNSUPPORTED);
        }
        Ok(QualifiedImage {
            image_id: self.target.as_str(),
            source_image_id: self.source.as_str(),
            client_manifest_digest: self.manifest.as_str(),
        })
    }
}

impl Selection {
    fn validate(&self, source: &str, target: &str) -> Result<bool, &'static str> {
        match self {
            Self::Current { source_image_ids } | Self::Plan { source_image_ids } => {
                eligible(source_image_ids, target, source)?;
                Ok(matches!(self, Self::Current { .. }))
            }
            Self::RetainedPlan {
                source_image_ids,
                active_image_id,
                recorded_source_image_id,
            } => {
                if source != recorded_source_image_id {
                    return Err(SOURCE_UNSUPPORTED);
                }
                eligible(source_image_ids, active_image_id, source)?;
                eligible(source_image_ids, active_image_id, target)?;
                Ok(false)
            }
            Self::Recorded { require_ancestor } => Ok(*require_ancestor),
        }
    }
}

fn has_plan_source(labels: Option<&HashMap<String, String>>) -> bool {
    labels.is_some_and(|labels| {
        [INIT_LABEL, PLAN_SOURCE_READ_LABEL]
            .iter()
            .all(|key| labels.get(*key).is_some_and(|value| value == "v1"))
    })
}

fn eligible(bases: &[String], active: &str, id: &str) -> Result<(), &'static str> {
    (id == active || bases.iter().any(|base| base == id))
        .then_some(())
        .ok_or(SOURCE_UNSUPPORTED)
}

fn arguments(id: &WorkerImageId) -> Vec<String> {
    inspect_arguments(id.as_str())
}

fn inspect_arguments(id: &str) -> Vec<String> {
    ["image", "inspect", id].map(str::to_owned).into()
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Inspection {
    id: String,
    #[serde(rename = "RootFS")]
    root_fs: RootFs,
    config: Config,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RootFs {
    layers: Vec<String>,
}

#[derive(Deserialize)]
struct Config {
    #[serde(rename = "Entrypoint", deserialize_with = "Deserialize::deserialize")]
    _entrypoint: Option<Vec<String>>,
    #[serde(rename = "Cmd")]
    _cmd: Option<Vec<String>>,
    #[serde(rename = "Labels", deserialize_with = "Deserialize::deserialize")]
    labels: Option<HashMap<String, String>>,
}

fn parse_inspection(wire: &str) -> Result<Inspection, &'static str> {
    if wire.len() > MAX_BYTES {
        return Err(INVALID);
    }
    let [response] = serde_json::from_str(wire).map_err(|_| INVALID)?;
    Ok(response)
}

#[cfg(test)]
mod tests;
