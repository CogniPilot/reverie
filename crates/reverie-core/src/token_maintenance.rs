//! Decide when token-based session maintenance may write a terminal command.

use std::cmp::Ordering;

const INITIAL_DELAY_MS: u32 = 1000;
const RETRY_DELAY_MS: u32 = 2000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Compact,
    Clear,
}

impl Mode {
    const fn default_threshold(self) -> f64 {
        match self {
            Self::Compact => 110_000.0,
            Self::Clear => 140_000.0,
        }
    }

    const fn cooldown(self) -> u32 {
        match self {
            Self::Compact => 10_000,
            Self::Clear => 5_000,
        }
    }
}

pub struct Settings {
    pub enabled: bool,
    pub threshold: f64,
}

impl Settings {
    fn new(mode: Mode, threshold: Option<f64>) -> Self {
        Self {
            enabled: false,
            threshold: threshold.unwrap_or_else(|| mode.default_threshold()),
        }
    }
}

#[derive(PartialEq, Eq)]
enum Phase {
    Waiting,
    Writing,
    Cooling,
}

struct Flight {
    mode: Mode,
    generation: u32,
    phase: Phase,
}

pub struct Trigger {
    pub mode: Mode,
    pub generation: u32,
    pub delay: u32,
}

pub enum Next {
    Retry(u32),
    Write(Vec<u16>),
}

pub struct TokenMaintenance {
    compact: Settings,
    clear: Settings,
    prompt: Vec<u16>,
    generation: u32,
    active: Option<Flight>,
}

impl TokenMaintenance {
    pub fn new(compact: Option<f64>, clear: Option<f64>) -> Self {
        Self {
            compact: Settings::new(Mode::Compact, compact),
            clear: Settings::new(Mode::Clear, clear),
            prompt: Vec::new(),
            generation: 0,
            active: None,
        }
    }

    pub fn settings(&self, mode: Mode) -> &Settings {
        match mode {
            Mode::Compact => &self.compact,
            Mode::Clear => &self.clear,
        }
    }

    pub fn prompt(&self) -> &[u16] {
        &self.prompt
    }

    pub fn configure(
        &mut self,
        mode: Mode,
        enabled: bool,
        threshold: Option<f64>,
        prompt: Option<Vec<u16>>,
    ) -> bool {
        let settings = match mode {
            Mode::Compact => &mut self.compact,
            Mode::Clear => &mut self.clear,
        };
        settings.enabled = enabled;
        if mode == Mode::Compact
            && let Some(prompt) = prompt
        {
            self.prompt = prompt;
        }
        let Some(threshold) = threshold else {
            return true;
        };
        let valid = threshold.is_nan() || (1000.0..=500_000.0).contains(&threshold);
        settings.threshold = if valid {
            threshold
        } else {
            mode.default_threshold()
        };
        valid
    }

    pub fn running(&self, mode: Mode) -> bool {
        self.active
            .as_ref()
            .is_some_and(|flight| flight.mode == mode)
    }

    /// Admit at most one job per reading, with compaction taking precedence.
    pub fn admit(&mut self, tokens: f64) -> Option<Trigger> {
        if self.active.is_some() {
            return None;
        }
        let mode = [Mode::Compact, Mode::Clear].into_iter().find(|&mode| {
            let settings = self.settings(mode);
            settings.enabled
                && matches!(
                    tokens.partial_cmp(&settings.threshold),
                    Some(Ordering::Greater | Ordering::Equal)
                )
        })?;
        self.generation = self.generation.checked_add(1)?;
        self.active = Some(Flight {
            mode,
            generation: self.generation,
            phase: Phase::Waiting,
        });
        Some(Trigger {
            mode,
            generation: self.generation,
            delay: INITIAL_DELAY_MS,
        })
    }

    pub fn next(&mut self, generation: u32, working: bool) -> Option<Next> {
        let flight = self.active.as_mut()?;
        if flight.generation != generation || flight.phase != Phase::Waiting {
            return None;
        }
        if working {
            return Some(Next::Retry(RETRY_DELAY_MS));
        }
        flight.phase = Phase::Writing;
        let command = match flight.mode {
            Mode::Compact if !self.prompt.is_empty() => "/compact "
                .encode_utf16()
                .chain(self.prompt.iter().copied())
                .chain([0x000d])
                .collect(),
            Mode::Compact => "/compact\r".encode_utf16().collect(),
            Mode::Clear => "/clear\r".encode_utf16().collect(),
        };
        Some(Next::Write(command))
    }

    pub fn cooldown(&mut self, generation: u32) -> Option<u32> {
        let flight = self.active.as_mut()?;
        if flight.generation != generation || flight.phase != Phase::Writing {
            return None;
        }
        flight.phase = Phase::Cooling;
        Some(flight.mode.cooldown())
    }

    pub fn is_writing(&self, generation: u32) -> bool {
        self.active
            .as_ref()
            .is_some_and(|flight| flight.generation == generation && flight.phase == Phase::Writing)
    }

    pub fn is_cooling(&self, generation: u32) -> bool {
        self.active
            .as_ref()
            .is_some_and(|flight| flight.generation == generation && flight.phase == Phase::Cooling)
    }

    pub fn finish(&mut self, generation: u32) -> bool {
        if self.is_cooling(generation) {
            self.cancel();
            return true;
        }
        false
    }

    /// Retire a flight whose terminal adapter did not claim its turn.
    pub fn abandon(&mut self, generation: u32) {
        if self
            .active
            .as_ref()
            .is_some_and(|flight| flight.generation == generation)
        {
            self.cancel();
        }
    }

    pub fn cancel(&mut self) {
        self.active = None;
    }
}

#[cfg(test)]
mod tests;
