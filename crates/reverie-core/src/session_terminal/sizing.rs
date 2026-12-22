//! Sizing arbitration for the desktop and smaller viewers of one terminal.
use std::collections::HashSet;

const DESKTOP_IDLE_MS: f64 = 90_000.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dimensions {
    pub cols: u32,
    pub rows: u32,
}

impl Dimensions {
    pub fn needs_resize(self, current: Self, force: bool) -> bool {
        force || self != current
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum Viewport {
    #[default]
    Unspecified,
    Desktop,
    Small,
}

#[derive(Default)]
pub struct TerminalSizing {
    desktops: HashSet<u64>,
    desktop_activity: f64,
    desktop_size: Option<Dimensions>,
    small_override: bool,
}

impl TerminalSizing {
    pub fn desktop_connected(&mut self, connection: u64, now: f64) {
        self.desktops.insert(connection);
        self.desktop_activity = now;
    }

    pub fn desktop_disconnected(&mut self, connection: u64) {
        self.desktops.remove(&connection);
    }

    pub fn clear_desktop_connections(&mut self) {
        self.desktops.clear();
    }

    pub fn desktop_activity(&mut self, now: f64) -> Option<Dimensions> {
        self.desktop_activity = now;
        if self.small_override && self.desktop_size.is_some() {
            self.small_override = false;
            self.desktop_size
        } else {
            None
        }
    }

    /// Apply a resize only to a known terminal. A sleeping desktop may reclaim its size on input.
    pub fn target(
        &mut self,
        requested: Dimensions,
        current: Option<Dimensions>,
        viewport: Viewport,
        force: bool,
        now: f64,
    ) -> Option<Dimensions> {
        match viewport {
            Viewport::Desktop => {
                self.desktop_activity = now;
                self.desktop_size = Some(requested);
                self.small_override = false;
            }
            Viewport::Small if !self.desktops.is_empty() => {
                if now - self.desktop_activity < DESKTOP_IDLE_MS {
                    return None;
                }
                self.small_override = true;
            }
            _ => {}
        }
        current.filter(|dims| requested.needs_resize(*dims, force))?;
        Some(requested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_desktop_blocks_even_a_forced_resize_and_reclaims_after_idle() {
        let wide = Dimensions {
            cols: 140,
            rows: 45,
        };
        let narrow = Dimensions { cols: 56, rows: 24 };
        let mut sizing = TerminalSizing::default();
        sizing.desktop_connected(1, 100.0);
        assert_eq!(
            sizing.target(wide, Some(wide), Viewport::Desktop, false, 100.0),
            None
        );
        assert_eq!(
            sizing.target(narrow, Some(wide), Viewport::Small, true, 90_099.0),
            None
        );
        assert_eq!(
            sizing.target(narrow, Some(wide), Viewport::Small, false, 90_100.0),
            Some(narrow)
        );
        assert_eq!(sizing.desktop_activity(91_000.0), Some(wide));
        assert_eq!(sizing.desktop_activity(92_000.0), None);
    }
}
