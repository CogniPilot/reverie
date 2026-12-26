//! Short-lived pane death observations for session waits.
use crate::office_sessions::pane_waits::PaneReads;
use reverie_contracts::terminal_lane_v1::Registration;

#[derive(PartialEq, Eq)]
pub(super) struct WaitPane {
    pub(super) registration: Registration,
    pub(super) name: String,
    pub(super) pid: i32,
}

pub(super) type WaitPaneReads = PaneReads<WaitPane>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::Instant;

    #[test]
    fn old_results_expire_and_delayed_reads_do_not_replace_fresh_evidence() {
        let registration: Registration =
            serde_json::from_str(r#"{"sessionId":"synthetic-wait","generation":1}"#).unwrap();
        let pane = || WaitPane {
            registration: registration.clone(),
            name: "reverie-5a7e0001".into(),
            pid: 41,
        };
        let mut cache = WaitPaneReads::default();
        let old = Instant::now();
        let current = old + Duration::from_millis(10);
        cache.remember(pane(), current, true);
        cache.remember(pane(), old, false);
        assert_eq!(cache.recent(&pane(), current), Some(true));
        assert_eq!(
            cache.recent(&pane(), current + Duration::from_millis(750)),
            None
        );
    }
}
