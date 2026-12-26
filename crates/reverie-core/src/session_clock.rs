//! Session timestamps for pane quietness, public activity ordering and output.

const ATTACH_REPAINT_WINDOW_MS: f64 = 15_000.0;

pub struct SessionClock {
    observed_at: f64,
    published_at: f64,
    preserve_until: Option<f64>,
    output_at: Option<f64>,
}

impl SessionClock {
    pub fn new(now: f64, restored_activity: Option<f64>) -> Self {
        let restored = restored_activity.filter(|value| value.is_finite() && *value != 0.0);
        Self {
            // Idle detection measures quiet since this Office attached, including on recovery.
            observed_at: now,
            published_at: restored.unwrap_or(now),
            preserve_until: restored.map(|_| now + ATTACH_REPAINT_WINDOW_MS),
            output_at: None,
        }
    }

    pub fn observed_at(&self) -> f64 {
        self.observed_at
    }

    pub fn published_at(&self) -> f64 {
        self.published_at
    }

    pub fn output_at(&self) -> Option<f64> {
        self.output_at
    }

    /// A recovered pane's initial repaint must leave its previous public ordering intact.
    /// An explicit action or an observation at the end of the window publishes immediately.
    pub fn record_activity(&mut self, now: f64, explicit_action: bool) {
        self.observed_at = now;
        if explicit_action || self.preserve_until.is_none_or(|end| now >= end) {
            self.published_at = now;
            self.preserve_until = None;
        }
    }

    /// Terminal output can arrive before display filtering determines whether to mark activity.
    pub fn record_output(&mut self, now: f64) {
        self.output_at = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovered_repaint_updates_quietness_without_reordering_sessions() {
        let mut clock = SessionClock::new(100_000.0, Some(1_000.0));
        assert_eq!(clock.observed_at(), 100_000.0);
        assert_eq!(clock.published_at(), 1_000.0);
        assert_eq!(clock.output_at(), None);
        clock.record_output(114_998.0);
        assert_eq!(clock.observed_at(), 100_000.0);
        assert_eq!(clock.output_at(), Some(114_998.0));
        clock.record_activity(114_999.0, false);
        assert_eq!(clock.observed_at(), 114_999.0);
        assert_eq!(clock.published_at(), 1_000.0);
        clock.record_activity(115_000.0, false);
        assert_eq!(clock.published_at(), 115_000.0);
    }

    #[test]
    fn an_explicit_action_ends_the_inherited_ordering_window() {
        let mut clock = SessionClock::new(100_000.0, Some(1_000.0));
        clock.record_activity(100_002.0, true);
        assert_eq!(clock.published_at(), 100_002.0);
        clock.record_activity(100_003.0, false);
        assert_eq!(clock.published_at(), 100_003.0);
        assert_eq!(clock.output_at(), None);
    }

    #[test]
    fn fresh_sessions_and_empty_saved_stamps_publish_first_activity() {
        for restored in [None, Some(0.0), Some(f64::NAN)] {
            let mut clock = SessionClock::new(100_000.0, restored);
            assert_eq!(clock.published_at(), 100_000.0);
            clock.record_activity(100_001.0, false);
            assert_eq!(clock.published_at(), 100_001.0);
        }
    }
}
