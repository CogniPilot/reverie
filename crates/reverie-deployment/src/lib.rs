//! Registered console deployment application service. Its CLI and future HTTP
//! adapter share these operations; no request supplies engine argv or a shell.
mod adoption;
mod binds;
mod engine;
mod error;
pub use error::{DeploymentError, SourceRestore};
mod installation;
mod live_accounts;
mod model;
#[cfg(test)]
mod native_fixture;
mod networks;
mod operation;
mod pins;
mod rollout;
mod service;
#[cfg(test)]
mod test_namespace;
pub use adoption::{ClaimAdoptionPreview, DeploymentPreviewMode};
pub use live_accounts::{LiveAccountDispositionPreview, LiveAccountWriterPreview};
pub use model::{
    DeploymentPreview, DeploymentProfile, DeploymentStatus, EmployeeReadiness,
    ModelContainerPreview, ReadinessFailure, StoppedBackupEstimate, StoppedBackupPreview,
};
pub use rollout::{
    InitialWebsiteRolloutClosed, InitialWebsiteRolloutError, InitialWebsiteRolloutFailure,
    recover_uninstalled_website_actor, rollout_initial_website, update_uninstalled_website,
};
pub use service::{DeploymentService, LiveArchivePlacement, RETAINED_OPERATIONS};
type Result<T> = std::result::Result<T, DeploymentError>;
fn require(value: bool, code: &'static str) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(DeploymentError::new(code))
    }
}
