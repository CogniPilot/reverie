//! Prevent automated respawn from repeatedly losing the same client.

use super::context::valid_time;

const EXIT_THRESHOLD: usize = 5;
const WINDOW_MS: f64 = 10_000.;

#[derive(Default, Eq, PartialEq)]
enum Gate {
    #[default]
    Watching,
    Blocked,
    Reopened,
}

#[derive(Default)]
pub(super) struct CrashLoop {
    recent: Vec<f64>,
    gate: Gate,
}

impl CrashLoop {
    pub(super) fn blocked(&self) -> bool {
        self.gate == Gate::Blocked
    }

    pub(super) fn reopen(&mut self) {
        if self.blocked() {
            self.gate = Gate::Reopened;
        }
    }

    pub(super) fn record_exit(&mut self, exit_code: i32, monotonic: f64) -> Option<u32> {
        if !valid_time(monotonic) {
            return None;
        }
        if exit_code == 0 {
            self.recent.clear();
        } else {
            let cutoff = monotonic - WINDOW_MS;
            self.recent.retain(|&at| at > cutoff);
            self.recent.push(monotonic);
        }
        let count = self.recent.len();
        if !self.blocked() && (self.gate == Gate::Reopened || count >= EXIT_THRESHOLD) {
            self.gate = Gate::Blocked;
            return Some(u32::try_from(count).unwrap_or(u32::MAX));
        }
        None
    }
}

#[cfg(test)]
mod tests;
