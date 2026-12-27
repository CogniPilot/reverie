//! One-use evidence from an observed workspace settings operation.

use super::{Authority, Configuration};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone)]
pub struct WorkspacePreparation(Arc<Receipt>);

struct Receipt {
    workspace: Vec<u16>,
    configuration: Configuration,
    consumed: AtomicBool,
}

impl WorkspacePreparation {
    pub fn new(workspace: Vec<u16>, configuration: Configuration) -> Self {
        Self(Arc::new(Receipt {
            workspace,
            configuration,
            consumed: AtomicBool::new(false),
        }))
    }

    pub fn consume(&self, workspace: &[u16]) -> Configuration {
        if self.0.workspace == workspace && !self.0.consumed.swap(true, Ordering::Relaxed) {
            self.0.configuration
        } else {
            Configuration::Unknown
        }
    }
}

impl Authority {
    pub fn retain_workspace_preparation(&mut self, receipt: Option<&WorkspacePreparation>) {
        self.workspace_preparation = receipt.cloned();
    }

    pub fn take_workspace_preparation(&mut self) -> Option<WorkspacePreparation> {
        self.workspace_preparation.take()
    }
}

#[cfg(test)]
mod tests {
    use super::{Authority, Configuration, WorkspacePreparation};

    #[test]
    fn takes_the_same_receipt_from_the_session_and_preserves_exact_workspace_values() {
        let mut office = Authority::default();
        let receipt = WorkspacePreparation::new(vec![0xd800], Configuration::Prepared);
        office.retain_workspace_preparation(Some(&receipt));
        let retained = office.take_workspace_preparation().unwrap();

        assert!(office.take_workspace_preparation().is_none());
        assert_eq!(retained.consume(&[0xfffd]), Configuration::Unknown);
        assert_eq!(retained.consume(&[0xd800]), Configuration::Prepared);
        assert_eq!(receipt.consume(&[0xd800]), Configuration::Unknown);
    }

    #[test]
    fn only_the_original_current_workspace_start_can_use_its_configuration() {
        let mut office = Authority::default();
        let mut start = office
            .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), true)
            .unwrap();
        let other = Authority::default();

        assert!(!other.configure_workspace_start(&mut start, Configuration::Prepared));
        assert!(office.configure_workspace_start(&mut start, Configuration::Prepared));
        assert!(!office.configure_workspace_start(&mut start, Configuration::OptedOut));
        assert_eq!(other.workspace_start_configuration(&start), None);
        assert_eq!(
            office.workspace_start_configuration(&start),
            Some(Configuration::Prepared)
        );
        assert!(office.finish_workspace_start(&start));
        assert_eq!(office.workspace_start_configuration(&start), None);
    }

    #[test]
    fn only_the_original_start_consumes_the_retained_settings_evidence() {
        let mut office = Authority::default();
        let receipt = WorkspacePreparation::new(vec![42], Configuration::Prepared);
        office.retain_workspace_preparation(Some(&receipt));
        let mut start = office
            .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), true)
            .unwrap();

        assert!(!Authority::default().configure_prepared_workspace_start(&mut start, &[42]));
        assert!(office.configure_prepared_workspace_start(&mut start, &[42]));
        assert_eq!(
            office.workspace_start_configuration(&start),
            Some(Configuration::Prepared)
        );
        assert_eq!(receipt.consume(&[42]), Configuration::Unknown);
        assert!(!office.configure_prepared_workspace_start(&mut start, &[42]));
    }
}
