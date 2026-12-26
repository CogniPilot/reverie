//! Select a usable laptop image from a configured pin and retained evidence.
//! Check results authorize no Docker mutations or provider dispatch.
use super::{
    CLIENT_LABEL, INVALID, MAX_BYTES, QualificationError, TOOLS_LABEL, has_plan_source,
    inspect_arguments,
};
use reverie_contracts::{boxed_provider::PROBE_LABEL, worker_image_switch::WorkerImageId};
use reverie_core::operations::JournalDigest;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
};

const FIXED: &str = "Fixed qualified worker image required";
const DECISION: &str = "Invalid laptop image selection evidence";
const ENGINE_UNKNOWN: &str = "the container engine could not show it just now";
const NO_TOOLS_LABEL: &str =
    "it was built without the worker tools (it has no org.reverie.worker-tools.manifest label)";
const LIST_ARGS: [&str; 6] = ["image", "ls", "--all", "--no-trunc", "--format", "{{.ID}}"];

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Image {
    image_id: String,
    client_manifest_digest: String,
}

impl Image {
    pub fn new(image_id: String, client_manifest_digest: String) -> Option<Self> {
        WorkerImageId::parse(&image_id).ok()?;
        JournalDigest::parse(&client_manifest_digest).ok()?;
        Some(Self {
            image_id,
            client_manifest_digest,
        })
    }

    pub fn image_id(&self) -> &str {
        &self.image_id
    }

    pub fn client_manifest_digest(&self) -> &str {
        &self.client_manifest_digest
    }

    pub fn parse(wire: &str) -> Result<Self, &'static str> {
        if wire.len() > MAX_BYTES {
            return Err(FIXED);
        }
        serde_json::from_str::<ImageData>(wire)
            .map_err(|_| FIXED)?
            .validate()
            .ok_or(FIXED)
    }

    /// A listing can prove absence; failed or mismatched inspect is uncertain.
    pub async fn observe<E, F>(
        &self,
        read: impl Fn(Vec<String>) -> F,
    ) -> Result<Metadata, QualificationError<E>>
    where
        F: Future<Output = Result<String, E>>,
    {
        let listed = read(LIST_ARGS.map(str::to_owned).into())
            .await
            .map_err(QualificationError::Read)?;
        if !listed.split('\n').any(|id| id == self.image_id) {
            return Ok(Metadata::Refused {
                why: "the container engine does not have it",
            });
        }
        let wire = read(inspect_arguments(&self.image_id))
            .await
            .map_err(QualificationError::Read)?;
        self.inspect(&wire).map_err(QualificationError::Inspection)
    }

    fn inspect(&self, wire: &str) -> Result<Metadata, &'static str> {
        if wire.len() > MAX_BYTES {
            return Err(INVALID);
        }
        let [found]: [Readback; 1] = serde_json::from_str(wire).map_err(|_| INVALID)?;
        if found.id != self.image_id {
            return Err("Laptop image identity changed");
        }
        let labels = found.config.labels.unwrap_or_default();
        let Some(tools) = labels
            .get(TOOLS_LABEL)
            .filter(|digest| JournalDigest::parse(digest).is_ok())
        else {
            return Ok(Metadata::Refused {
                why: NO_TOOLS_LABEL,
            });
        };
        if labels.get(CLIENT_LABEL) != Some(&self.client_manifest_digest) {
            return Ok(Metadata::Refused {
                why: "it carries another worker client than the one on record for it",
            });
        }
        Ok(Metadata::Labelled {
            tools_manifest_digest: tools.clone(),
            native_probe: labels.get(PROBE_LABEL).is_some_and(|label| label == "v1"),
            plan_source: has_plan_source(Some(&labels)),
        })
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Metadata {
    Refused {
        why: &'static str,
    },
    Labelled {
        tools_manifest_digest: String,
        native_probe: bool,
        plan_source: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Readback {
    id: String,
    config: Labels,
}

#[derive(Deserialize)]
struct Labels {
    #[serde(rename = "Labels", deserialize_with = "Deserialize::deserialize")]
    labels: Option<HashMap<String, String>>,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Effect {
    Check { image: Image, configured: bool },
    Candidates,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageData {
    image_id: String,
    client_manifest_digest: String,
}

impl ImageData {
    fn validate(self) -> Option<Image> {
        Image::new(self.image_id, self.client_manifest_digest)
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum Check {
    Usable { tools_manifest_digest: String },
    Refused { why: String },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    image_id: String,
    why: String,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Decision {
    Configured {
        image: Image,
        tools_manifest_digest: String,
    },
    KnownGood {
        image: Image,
        tools_manifest_digest: String,
        configured: Image,
        why: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        confirmed_at: Option<u64>,
    },
    Held {
        configured: Image,
        why: String,
        tried: Vec<Refusal>,
    },
}

#[derive(Debug)]
pub enum SelectionError<E> {
    Evidence(&'static str),
    Read(E),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    #[serde(flatten)]
    image: ImageData,
    confirmed_at: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidates {
    known_good: Vec<Candidate>,
    used: Vec<serde_json::Value>,
}

impl Candidates {
    fn ordered(self, configured: &Image) -> impl Iterator<Item = (Image, Option<u64>)> + use<> {
        let mut seen = HashSet::from([configured.image_id.clone()]);
        let used = self.used.into_iter().filter_map(|image| {
            Some(Candidate {
                image: serde_json::from_value(image).ok()?,
                confirmed_at: None,
            })
        });
        self.known_good
            .into_iter()
            .chain(used)
            .filter_map(move |row| {
                let image = row.image.validate()?;
                seen.insert(image.image_id.clone())
                    .then_some((image, row.confirmed_at))
            })
    }
}

/// Read-only preflight and tools qualification use the same fallback order.
pub fn ordered_candidates(
    wire: &str,
    configured: &Image,
) -> Option<impl Iterator<Item = (Image, Option<u64>)> + use<>> {
    Some(decode::<Candidates>(wire)?.ordered(configured))
}

/// Probe the configured image before consulting retained fallbacks. An
/// uncertain configured read aborts. For a fallback it records a refusal.
pub async fn select<E, F>(
    configured: Image,
    effect: impl Fn(Effect) -> F,
) -> Result<Decision, SelectionError<E>>
where
    F: Future<Output = Result<String, E>>,
{
    let result = effect(Effect::Check {
        image: configured.clone(),
        configured: true,
    })
    .await
    .map_err(SelectionError::Read)?;
    let why = match checked(&result, false).map_err(SelectionError::Evidence)? {
        Check::Usable {
            tools_manifest_digest,
        } => {
            return Ok(Decision::Configured {
                image: configured,
                tools_manifest_digest,
            });
        }
        Check::Refused { why } => why,
    };
    let wire = effect(Effect::Candidates)
        .await
        .map_err(SelectionError::Read)?;
    let candidates =
        ordered_candidates(&wire, &configured).ok_or(SelectionError::Evidence(DECISION))?;
    let mut tried = Vec::new();
    for (image, confirmed_at) in candidates {
        let result = effect(Effect::Check {
            image: image.clone(),
            configured: false,
        })
        .await
        .map_err(SelectionError::Read)?;
        match checked(&result, true).map_err(SelectionError::Evidence)? {
            Check::Usable {
                tools_manifest_digest,
            } => {
                return Ok(Decision::KnownGood {
                    image,
                    tools_manifest_digest,
                    configured,
                    why,
                    confirmed_at,
                });
            }
            Check::Refused { why } => tried.push(Refusal {
                image_id: image.image_id,
                why,
            }),
        }
    }
    Ok(Decision::Held {
        configured,
        why,
        tried,
    })
}

fn checked(wire: &str, fallback: bool) -> Result<Check, &'static str> {
    let check: Option<Check> = decode(wire).ok_or(DECISION)?;
    match check {
        Some(Check::Usable {
            tools_manifest_digest,
        }) if JournalDigest::parse(&tools_manifest_digest).is_err() => Err(DECISION),
        Some(check) => Ok(check),
        None if fallback => Ok(Check::Refused {
            why: ENGINE_UNKNOWN.to_owned(),
        }),
        None => Err(DECISION),
    }
}

fn decode<T: serde::de::DeserializeOwned>(wire: &str) -> Option<T> {
    (wire.len() <= MAX_BYTES)
        .then(|| serde_json::from_str(wire).ok())
        .flatten()
}

#[cfg(test)]
mod tests;
