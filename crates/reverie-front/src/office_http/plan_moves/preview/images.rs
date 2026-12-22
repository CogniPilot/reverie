//! Screen installed target candidates without starting a tools probe during preview.
use super::{Preview, Problem, SOURCE_CHANGED, UNAVAILABLE};
use reverie_contracts::docker_worker_selection::RecordImage;
use reverie_host::office_worker_images::{
    QualificationError,
    laptop::{self, Image, Metadata},
};
use reverie_store::{boxed_worker::published_laptop_images, laptop_image_history::History};
use serde_json::json;

const UNCONFIRMED: Problem = Problem::new(503, "The replacement laptop image could not be checked");
const NO_IMAGE: Problem = Problem::new(
    409,
    "No compatible laptop image is available for this plan move",
);

#[derive(PartialEq, Eq)]
struct Evidence {
    history: Option<History>,
    used: Vec<RecordImage>,
}

impl Preview<'_> {
    pub(super) async fn require_candidate_image(&self) -> Result<(), Problem> {
        let evidence = self.image_evidence().await?;
        let eligible = self.has_eligible_image(&evidence).await?;
        self.current().await?;
        if self.image_evidence().await? != evidence {
            return Err(SOURCE_CHANGED);
        }
        eligible.then_some(()).ok_or(NO_IMAGE)
    }

    async fn has_eligible_image(&self, evidence: &Evidence) -> Result<bool, Problem> {
        let configured = &self.installation.worker_image;
        if self.check_image(configured, evidence, true).await? {
            return Ok(true);
        }
        let known = evidence
            .history
            .as_ref()
            .map(History::confirmed)
            .unwrap_or_default();
        let wire = json!({"knownGood":known, "used":evidence.used}).to_string();
        let candidates = laptop::ordered_candidates(&wire, configured).ok_or(UNCONFIRMED)?;
        for (image, _) in candidates {
            if self.check_image(&image, evidence, false).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn image_evidence(&self) -> Result<Evidence, Problem> {
        let owner = self.office.input_owner.clone();
        self.office
            .reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                let history = History::observe(root).map_err(|_| ())?;
                let used = published_laptop_images(root).map_err(|_| ())?;
                owner.check(root).map_err(|_| ())?;
                Ok(Evidence { history, used })
            })
            .await
            .map_err(|_| UNAVAILABLE)
    }

    async fn check_image(
        &self,
        image: &Image,
        evidence: &Evidence,
        configured: bool,
    ) -> Result<bool, Problem> {
        let source = self.selected.source.worker.worker.image();
        let eligible = compatible(
            image,
            &self.installation.worker_image,
            &self.installation.source_images,
            source,
        );
        let refuted = evidence
            .history
            .as_ref()
            .is_some_and(|history| history.is_refuted(image.image_id()));
        if !eligible || refuted {
            return Ok(false);
        }
        match image.observe(|args| self.read_image(args)).await {
            Ok(Metadata::Labelled { plan_source, .. }) => Ok(plan_source),
            Ok(Metadata::Refused { .. }) => Ok(false),
            Err(QualificationError::Read(ReadError::Scope(problem))) => Err(problem),
            Err(_) if configured => Err(UNCONFIRMED),
            Err(_) => Ok(false),
        }
    }

    async fn read_image(&self, arguments: Vec<String>) -> Result<String, ReadError> {
        self.command(arguments)
            .await
            .map_err(ReadError::Scope)?
            .ok_or(ReadError::Engine)
    }
}

enum ReadError {
    Scope(Problem),
    Engine,
}

fn compatible(image: &Image, configured: &Image, allowed: &[String], source: &str) -> bool {
    image.client_manifest_digest() == configured.client_manifest_digest()
        && (source == image.image_id()
            || source == configured.image_id()
            || allowed.iter().any(|id| id == source))
}

#[cfg(test)]
mod tests;
