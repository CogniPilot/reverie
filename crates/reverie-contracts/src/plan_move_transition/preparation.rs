//! Choose the exact worker image evidence required before stopping a plan's source.
use super::{INVALID, Result, entry, evidence::required, object, phase, text};
use crate::{js_json::Object, worker_image_switch::WorkerImageId};
use reverie_core::operations::JournalDigest;

const EARLIER_IMAGE: &str = concat!(
    "A plan move cannot be made right now: the office makes laptops from an earlier laptop image, because the image ",
    "it is configured with cannot host an agent, and that earlier image carries another worker client than this ",
    "office was built with. Nothing was stopped or changed, and the employee keeps their laptop. Plan moves work ",
    "again with an office release whose laptop image carries the worker tools."
);
const CURRENT_PAIR_CHANGED: &str = "The current default worker/client pair changed";
const TARGET_CHANGED: &str = "The selected target image changed";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageQualification {
    InspectInstalled,
    QualifyReservation,
    ConfirmSelection,
}

impl ImageQualification {
    pub fn code(self) -> &'static str {
        match self {
            Self::InspectInstalled => "inspect-installed",
            Self::QualifyReservation => "qualify-reservation",
            Self::ConfirmSelection => "confirm-selection",
        }
    }
}

pub struct ImagePreparation {
    expected: ReplacementImage,
    required: ImageQualification,
}

impl ImagePreparation {
    pub fn parse(wire: &str) -> Result<Self> {
        let row = object(wire)?;
        let target = required(required(&row, "seed")?, "target")?;
        Ok(Self {
            expected: ReplacementImage::read(required(target, "workerImage")?)?,
            required: qualification(&row)?,
        })
    }

    pub fn protocol_digest<'a>(&'a self, configured: &'a str) -> &'a str {
        match self.required {
            ImageQualification::ConfirmSelection => self.expected.laptop.manifest.as_str(),
            _ => configured,
        }
    }

    pub fn require_image(
        &self,
        observed: &str,
        active: &str,
        configured_manifest: &str,
    ) -> Result<ImageQualification> {
        let active = LaptopImage::read(&object(active)?)?;
        if active.manifest.as_str() != configured_manifest {
            return Err(EARLIER_IMAGE);
        }
        let observed = ReplacementImage::read(&object(observed)?)?;
        match self.required {
            ImageQualification::ConfirmSelection if observed != self.expected => {
                Err(TARGET_CHANGED)
            }
            ImageQualification::ConfirmSelection => Ok(self.required),
            _ if active != observed.laptop || observed.source != self.expected.source => {
                Err(CURRENT_PAIR_CHANGED)
            }
            _ => Ok(self.required),
        }
    }
}

fn qualification(row: &Object) -> Result<ImageQualification> {
    use ImageQualification::{ConfirmSelection, InspectInstalled, QualifyReservation};
    if entry(row, "paidDispatch")?.is_some() {
        return Ok(ConfirmSelection);
    }
    match (
        entry(row, "sourceStop")?,
        entry(row, "sourceReader")?,
        entry(row, "work")?,
    ) {
        (None, None, None) => Ok(QualifyReservation),
        (Some(stop), Some(reader), Some(work))
            if phase(stop) == "closed"
                && phase(reader) == "closed"
                && phase(work) == "identity-ready"
                && entry(work, "destination")?.is_some() =>
        {
            Ok(InspectInstalled)
        }
        _ => Ok(ConfirmSelection),
    }
}

#[derive(PartialEq, Eq)]
struct LaptopImage {
    id: WorkerImageId,
    manifest: JournalDigest,
}

impl LaptopImage {
    fn read(row: &Object) -> Result<Self> {
        Ok(Self {
            id: WorkerImageId::parse(&text(row, "imageId")).map_err(|_| INVALID)?,
            manifest: JournalDigest::parse(&text(row, "clientManifestDigest"))
                .map_err(|_| INVALID)?,
        })
    }
}

#[derive(PartialEq, Eq)]
struct ReplacementImage {
    laptop: LaptopImage,
    source: WorkerImageId,
}

impl ReplacementImage {
    fn read(row: &Object) -> Result<Self> {
        if row.len() != 3 {
            return Err(INVALID);
        }
        Ok(Self {
            laptop: LaptopImage::read(row)?,
            source: WorkerImageId::parse(&text(row, "sourceImageId")).map_err(|_| INVALID)?,
        })
    }
}

#[cfg(test)]
mod tests;
