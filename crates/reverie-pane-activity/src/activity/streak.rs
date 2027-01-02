//! One sustained-output tracker shared by the front and compatibility transports.
use super::{
    ACTIVITY_GAP_MS, ActivityStreak, IDLE_SILENCE_MS, WORKING_STREAK_MS, is_pane_quiet,
    is_sustained_activity, track_activity_streak,
};

#[derive(Default)]
pub struct ActivityTracker(Option<ActivityStreak>);

impl ActivityTracker {
    pub fn record(&mut self, now: u64) -> bool {
        self.0 = Some(track_activity_streak(self.0, now, ACTIVITY_GAP_MS));
        is_sustained_activity(self.0, WORKING_STREAK_MS)
    }

    pub fn can_mark_working(&self, last_activity_at: u64, now: u64, working: Option<bool>) -> bool {
        working != Some(false)
            && is_sustained_activity(self.0, WORKING_STREAK_MS)
            && !is_pane_quiet(last_activity_at, now, IDLE_SILENCE_MS)
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }
}
