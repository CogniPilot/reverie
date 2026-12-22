//! Select the only permissible source-stop step from a fresh observation
//! and the original durable stop intent. This carries no native effect proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopIntent {
    Unissued,
    Issued,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Init {
    pub pid: u32,
    pub start_ticks: String,
}

#[derive(Debug, Eq, PartialEq)]
pub enum StopAction {
    AlreadyClosed,
    RecordObservedClosure,
    PrepareOriginalStop,
}

pub fn stop_action(
    intent: StopIntent,
    original: Option<&Init>,
    observed: Option<&Init>,
) -> Result<StopAction, &'static str> {
    match (intent, observed) {
        (StopIntent::Closed, None) => Ok(StopAction::AlreadyClosed),
        (StopIntent::Closed, Some(_)) => Err("The original source became live again"),
        (StopIntent::Issued, Some(_)) => Err("The original source STOP outcome is unconfirmed"),
        (_, None) => Ok(StopAction::RecordObservedClosure),
        (StopIntent::Unissued, Some(init)) if original == Some(init) => {
            Ok(StopAction::PrepareOriginalStop)
        }
        (StopIntent::Unissued, Some(_)) => Err("The source init incarnation changed"),
    }
}

pub fn original_init_current(original: Option<&Init>, observed: Option<&Init>) -> bool {
    original
        .zip(observed)
        .is_some_and(|(original, observed)| original == observed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_original_live_init_can_earn_a_first_stop() {
        let old = Init {
            pid: 50,
            start_ticks: "800".into(),
        };
        let reused = Init {
            pid: 50,
            start_ticks: "801".into(),
        };
        assert_eq!(
            stop_action(StopIntent::Unissued, Some(&old), Some(&old)),
            Ok(StopAction::PrepareOriginalStop)
        );
        assert!(stop_action(StopIntent::Unissued, Some(&old), Some(&reused)).is_err());
        assert!(stop_action(StopIntent::Unissued, None, Some(&old)).is_err());
        assert_eq!(
            stop_action(StopIntent::Unissued, Some(&old), None),
            Ok(StopAction::RecordObservedClosure)
        );
        assert!(original_init_current(Some(&old), Some(&old)));
        assert!(!original_init_current(Some(&old), Some(&reused)));
        assert!(!original_init_current(None, None));
    }

    #[test]
    fn existing_stop_receipts_observe_but_cannot_dispatch_another_stop() {
        let init = Init {
            pid: 50,
            start_ticks: "800".into(),
        };
        assert_eq!(
            stop_action(StopIntent::Issued, Some(&init), None),
            Ok(StopAction::RecordObservedClosure)
        );
        assert_eq!(
            stop_action(StopIntent::Closed, Some(&init), None),
            Ok(StopAction::AlreadyClosed)
        );
        assert_eq!(
            stop_action(StopIntent::Issued, Some(&init), Some(&init)),
            Err("The original source STOP outcome is unconfirmed")
        );
        assert_eq!(
            stop_action(StopIntent::Closed, Some(&init), Some(&init)),
            Err("The original source became live again")
        );
    }
}
