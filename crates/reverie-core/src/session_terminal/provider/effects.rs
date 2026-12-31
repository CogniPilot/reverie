//! A launch policy can call back into the terminal. A preliminary check only
//! decides whether to ask it. Recheck every local hold after it returns.
use super::SessionTerminal;
use crate::employee_recovery::{DispatchGate, SessionRecovery};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectDenial {
    BoxedRecovery,
    Provider,
    Input,
    EmployeeRecovery,
    InitialLaunch,
}

impl SessionTerminal {
    pub fn employee_recovery(&self) -> &SessionRecovery {
        &self.employee_recovery
    }

    pub fn retain_employee_recovery(&mut self, original: &mut DispatchGate) -> bool {
        self.employee_recovery.retain(original)
    }

    pub fn release_refused_employee_recovery(&mut self, original: &DispatchGate) -> bool {
        self.employee_recovery.release_refused(original)
    }

    pub fn release_stopped_employee_recovery(&mut self, original: &mut DispatchGate) -> bool {
        if !self.employee_recovery.release_stopped(original) {
            return false;
        }
        self.replace_provider_hold(None);
        true
    }

    fn local_effect_check(&self) -> Result<(), EffectDenial> {
        if self.provider_hold_kind().is_some() {
            Err(EffectDenial::Provider)
        } else if self.unconfirmed_input_held() {
            Err(EffectDenial::Input)
        } else if self.employee_recovery.held() {
            Err(EffectDenial::EmployeeRecovery)
        } else {
            Ok(())
        }
    }

    pub fn can_check_provider_policy(&self) -> bool {
        self.local_effect_check().is_ok()
    }

    /// This check can refuse an effect. Dispatch still requires a permit for
    /// the original terminal. A viewer may attach without launching a provider.
    pub fn check_provider_effect(
        &self,
        initial_allowed: bool,
        boxed_recovery: bool,
    ) -> Result<(), EffectDenial> {
        if boxed_recovery {
            return Err(EffectDenial::BoxedRecovery);
        }
        self.local_effect_check()?;
        if !initial_allowed {
            return Err(EffectDenial::InitialLaunch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::{PanePlacement, provider::ProviderHoldKind};

    fn terminal() -> SessionTerminal {
        SessionTerminal::new(PanePlacement::Local, false, false, false)
    }

    #[test]
    fn checks_all_holds_again_after_the_external_policy_returns() {
        let mut session = terminal();
        assert!(session.can_check_provider_policy());
        assert_eq!(session.check_provider_effect(true, false), Ok(()));
        assert_eq!(
            session.check_provider_effect(false, false),
            Err(EffectDenial::InitialLaunch)
        );
        let mut gate = DispatchGate::default();
        assert!(session.retain_employee_recovery(&mut gate));
        assert!(!session.can_check_provider_policy());
        assert_eq!(
            session.check_provider_effect(true, false),
            Err(EffectDenial::EmployeeRecovery)
        );
        assert!(session.hold_unconfirmed_input());
        assert_eq!(
            session.check_provider_effect(true, false),
            Err(EffectDenial::Input)
        );
        for kind in [ProviderHoldKind::LoadedIntent, ProviderHoldKind::Intrinsic] {
            session.replace_provider_hold(Some(kind));
            assert_eq!(
                session.check_provider_effect(false, false),
                Err(EffectDenial::Provider)
            );
            assert_eq!(
                session.check_provider_effect(true, true),
                Err(EffectDenial::BoxedRecovery)
            );
        }
        session.replace_provider_hold(None);
        assert!(gate.refuse_unissued());
        assert!(session.release_refused_employee_recovery(&gate));
        assert!(!session.can_check_provider_policy());
        assert_eq!(
            session.check_provider_effect(true, false),
            Err(EffectDenial::Input)
        );
    }

    #[test]
    fn only_the_original_recovery_can_release_its_terminal() {
        let mut a = terminal();
        let mut b = terminal();
        let mut gate = DispatchGate::default();
        assert!(a.retain_employee_recovery(&mut gate));
        assert!(!b.retain_employee_recovery(&mut gate));
        assert!(!a.can_check_provider_policy());
        assert!(b.can_check_provider_policy());
        assert!(gate.refuse_unissued());
        assert!(!b.release_refused_employee_recovery(&gate));
        assert!(!a.can_check_provider_policy());
        assert!(a.release_refused_employee_recovery(&gate));
        assert_eq!(a.check_provider_effect(true, false), Ok(()));
    }
}
