//! Own the ordered start effects on the same employee and thread reservation.
use super::{LaunchClaim, LaunchFlights, Phase};
use crate::live_sessions::effects::{Driver, Sequence, Turn};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchEffect {
    ClaimIntent,
    RegisterSession,
    PrepareListeners,
    DeferLaunch,
    StartShell,
    StartInteractive,
    Publish,
}

impl LaunchEffect {
    fn launch(deferred: bool, shell: bool) -> Self {
        if deferred {
            Self::DeferLaunch
        } else if shell {
            Self::StartShell
        } else {
            Self::StartInteractive
        }
    }

    fn begins_dispatch(self) -> bool {
        matches!(
            self,
            Self::PrepareListeners | Self::DeferLaunch | Self::StartShell | Self::StartInteractive
        )
    }
}

impl LaunchFlights {
    pub fn reserve_session_creation(
        &mut self,
        claim: &LaunchClaim,
        now: f64,
    ) -> Option<Driver<LaunchEffect>> {
        use LaunchEffect::*;
        self.reserve_effects(
            claim,
            [ClaimIntent, RegisterSession, PrepareListeners, Publish],
            now,
        )
    }

    pub fn reserve_quick_start(
        &mut self,
        claim: &LaunchClaim,
        deferred: bool,
        shell: bool,
        now: f64,
    ) -> Option<Driver<LaunchEffect>> {
        use LaunchEffect::*;
        self.reserve_effects(
            claim,
            [ClaimIntent, LaunchEffect::launch(deferred, shell), Publish],
            now,
        )
    }

    fn reserve_effects<const N: usize>(
        &mut self,
        claim: &LaunchClaim,
        program: [LaunchEffect; N],
        now: f64,
    ) -> Option<Driver<LaunchEffect>> {
        let flight = self.owned_mut(claim)?;
        if flight.effects.is_some() || !flight.phase.can_dispatch(now) {
            return None;
        }
        let mut effects = Sequence::new(program.into());
        let driver = effects.reserve_driver()?;
        flight.effects = Some(effects);
        Some(driver)
    }

    pub fn authorize_launch_turn(
        &mut self,
        claim: &LaunchClaim,
        turn: &Turn<LaunchEffect>,
        current: bool,
        now: f64,
    ) -> bool {
        let Some(flight) = self.owned_mut(claim) else {
            return false;
        };
        let Some(effects) = &mut flight.effects else {
            return false;
        };
        let effect = turn.effect();
        let phase_current = if effect == LaunchEffect::Publish {
            matches!(flight.phase, Phase::Dispatching)
        } else {
            flight.phase.can_dispatch(now)
        };
        if !effects.authorize(turn, current && phase_current) {
            return false;
        }
        if effect.begins_dispatch() {
            flight.phase = Phase::Dispatching;
        }
        true
    }
}

#[cfg(test)]
mod tests;
