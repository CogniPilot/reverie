use super::{MAX_OUTPUT_UNITS, OutputDeadline, PendingFlush};

const INTERVAL_MS: f64 = 150.;
const RETAINED_UNITS: usize = 32 * 1024;

pub enum InteractiveBatch {
    Parse(Vec<u16>),
    Wait(OutputDeadline),
}

#[derive(Default)]
pub struct InteractiveOutput {
    last_at: Option<f64>,
    pending: Vec<u16>,
    deadline: PendingFlush,
}

impl InteractiveOutput {
    /// Briefly batch provider monitoring data. The live terminal stream does
    /// not pass through this buffer.
    pub fn push(&mut self, data: &[u16], now: f64) -> Option<InteractiveBatch> {
        if data.is_empty() || !valid_time(now) {
            return None;
        }
        let elapsed = self
            .last_at
            .map_or(INTERVAL_MS, |last| (now - last).max(0.));
        if elapsed >= INTERVAL_MS {
            self.pending.extend_from_slice(data);
            self.deadline.cancel();
            return Some(InteractiveBatch::Parse(self.take(now)));
        }
        self.append(data);
        self.deadline
            .arm((INTERVAL_MS - elapsed).ceil() as u64)
            .map(InteractiveBatch::Wait)
    }

    pub fn elapsed(&mut self, id: u32, now: f64) -> Option<Vec<u16>> {
        if !valid_time(now) || !self.deadline.take(id) {
            return None;
        }
        Some(self.take(now))
    }

    pub fn discard(&mut self) {
        self.deadline.cancel();
        self.last_at = None;
        self.pending = Vec::new();
    }

    fn take(&mut self, now: f64) -> Vec<u16> {
        self.last_at = Some(now);
        std::mem::take(&mut self.pending)
    }

    fn append(&mut self, data: &[u16]) {
        if self.pending.len().saturating_add(data.len()) > MAX_OUTPUT_UNITS {
            if data.len() >= RETAINED_UNITS {
                self.pending = data[data.len() - RETAINED_UNITS..].to_vec();
                return;
            }
            let retained = RETAINED_UNITS - data.len();
            self.pending = self.pending.split_off(self.pending.len() - retained);
        }
        self.pending.extend_from_slice(data);
    }
}

fn valid_time(now: f64) -> bool {
    now.is_finite() && now >= 0.
}

#[cfg(test)]
mod tests;
