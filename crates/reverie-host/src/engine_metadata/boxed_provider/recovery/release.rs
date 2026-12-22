//! Release the input hold only after the worker proves its settings are restored.
use super::{
    Attempt, BoxedProviderRecovery, BoxedRecoveryError, BoxedRecoveryScope, Incarnation,
    InputOwner, Pane, Phase, refused,
};
use reverie_contracts::boxed_provider::RecoveryRelease;

impl BoxedProviderRecovery {
    /// The caller verifies the published Office session still owns this adopted provider.
    pub fn cleanup_adopted(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        input: &InputOwner,
        authorized: impl Fn(&Attempt) -> bool,
    ) -> std::result::Result<Option<Phase>, BoxedRecoveryError> {
        self.check_cleanup(scope, input, authorized, true)
    }

    /// Read the worker's cleanup receipt after an ambiguous result or Office restart.
    pub fn reconcile_cleanup(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        input: &InputOwner,
        authorized: impl Fn(&Attempt) -> bool,
    ) -> std::result::Result<Option<Phase>, BoxedRecoveryError> {
        self.check_cleanup(scope, input, authorized, false)
    }

    fn check_cleanup(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        input: &InputOwner,
        authorized: impl Fn(&Attempt) -> bool,
        change: bool,
    ) -> std::result::Result<Option<Phase>, BoxedRecoveryError> {
        input.check(scope.root)?;
        let journal = scope.journal();
        let Some(attempt) = journal.inspect()? else {
            return Ok(None);
        };
        let current = || authorized(&attempt);
        if !current() {
            return Err(refused().into());
        }
        if attempt.phase() != Phase::Adopted {
            return Ok(Some(attempt.phase()));
        }
        let Some(binding) = self.cleanup_evidence(scope, &attempt, &current, change) else {
            return Ok(Some(Phase::Adopted));
        };
        if !current() {
            return Err(refused().into());
        }
        Ok(Some(journal.confirm_cleanup(&attempt, &binding)?.phase()))
    }

    fn cleanup_evidence(
        &self,
        scope: &BoxedRecoveryScope<'_>,
        attempt: &Attempt,
        current: &impl Fn() -> bool,
        change: bool,
    ) -> Option<[u8; 32]> {
        let (_, evidence) = self
            .observer
            .with_provider(
                scope.target,
                scope.deadline,
                scope.cancellation,
                current,
                |container, pane| {
                    let original = scope.original_pane(attempt, container)?;
                    let binding = scope.adopted_binding(attempt, container, pane)?;
                    let args = scope.target.probe.recovery_release_arguments(
                        &scope.target.container,
                        &original,
                        pane,
                        attempt.fresh_conversation(),
                        change,
                    )?;
                    let report = RecoveryRelease::decode(&self.run(scope, args, current)?)?;
                    (report == RecoveryRelease::Cleaned).then_some(binding)
                },
            )
            .ok()?;
        evidence
    }
}

impl BoxedRecoveryScope<'_> {
    pub(super) fn adopted_binding(
        &self,
        attempt: &Attempt,
        container: &Incarnation,
        pane: &Pane,
    ) -> Option<[u8; 32]> {
        let recorded = attempt.start_record()?.provider_binding()?;
        let current = self.fresh_binding(attempt, container, pane)?;
        (attempt.phase() == Phase::Adopted && *recorded == current).then_some(current)
    }
}
