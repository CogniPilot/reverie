use super::Reading;
use crate::terminal_pane::Liveness;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Claim {
    Auto,
    Running,
    Withdraw,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenEvidence {
    None,
    WorkingLine,
    Composer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    WorkingLine,
    Composer,
    OwnerAttested,
    EngineView,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotRunning {
    PaneExited,
    OwnerAttested,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeldReason {
    NoTerminal,
    LifecycleInProgress,
    PaneUnreadable,
    PaneChanged,
    ViewerPaneExited,
    ProviderNotVisible,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    NotHeld,
    Confirmed(Presence),
    NotRunning(NotRunning),
    Held(HeldReason),
}

pub fn screen_evidence(text: &[u16], mark: &[u16], working: bool) -> ScreenEvidence {
    if text.is_empty() {
        ScreenEvidence::None
    } else if working {
        ScreenEvidence::WorkingLine
    } else if !mark.is_empty() && text.windows(mark.len()).any(|window| window == mark) {
        ScreenEvidence::Composer
    } else {
        ScreenEvidence::None
    }
}

pub(super) fn decide(
    claim: Claim,
    pid: Option<f64>,
    pane_is_provider: bool,
    reading: Reading,
) -> Decision {
    if claim == Claim::Withdraw {
        return Decision::NotRunning(NotRunning::OwnerAttested);
    }
    if reading.before == Liveness::Dead || reading.after == Liveness::Dead {
        return if pane_is_provider {
            Decision::NotRunning(NotRunning::PaneExited)
        } else {
            Decision::Held(HeldReason::ViewerPaneExited)
        };
    }
    let (Liveness::Live(before), Liveness::Live(after)) = (reading.before, reading.after) else {
        return Decision::Held(HeldReason::PaneUnreadable);
    };
    if before <= 0 || before != after || Some(f64::from(before)) != pid {
        return Decision::Held(HeldReason::PaneChanged);
    }
    if claim == Claim::Running {
        return Decision::Confirmed(Presence::OwnerAttested);
    }
    match reading.screen {
        ScreenEvidence::WorkingLine => Decision::Confirmed(Presence::WorkingLine),
        ScreenEvidence::Composer => Decision::Confirmed(Presence::Composer),
        ScreenEvidence::None => Decision::Held(HeldReason::ProviderNotVisible),
    }
}
