//! Coalesce and settle status captures on the current pane.
use super::{ReadFence, ReadScope, SessionTerminal};

#[derive(Default)]
pub(in super::super) struct ScreenReads {
    latest: u32,
    discarded_through: u32,
    shared: [Option<SharedRead>; 2],
}

#[derive(Clone, Copy)]
struct SharedRead {
    id: u32,
    epoch: u32,
}

pub struct PaneScreenRead {
    fence: ReadFence,
    id: u32,
    slot: Option<usize>,
}

impl PaneScreenRead {
    pub fn id(&self) -> u32 {
        self.id
    }
}

pub enum PaneScreenReadStart {
    Join(u32),
    Capture(PaneScreenRead),
}

impl SessionTerminal {
    pub fn owns_pane_screen_read(&self, read: &PaneScreenRead) -> bool {
        read.fence.belongs_to(self)
    }

    pub fn pane_screen_read_current(&self, read: &PaneScreenRead) -> bool {
        read.fence.current(self)
            && read.id > self.screen_reads.discarded_through
            && read.slot.is_none_or(|slot| {
                self.screen_reads.shared[slot].is_some_and(|entry| entry.id == read.id)
            })
    }

    pub fn shared_pane_screen_read(&self, styled: bool) -> Option<u32> {
        let shared = self.screen_reads.shared[usize::from(styled)]?;
        (self.live_observation_epoch() == Some(shared.epoch)).then_some(shared.id)
    }

    pub fn begin_pane_screen_read(
        &mut self,
        share: bool,
        styled: bool,
        current_shared: Option<u32>,
    ) -> Option<PaneScreenReadStart> {
        let fence = ReadFence::new(self, ReadScope::Live)?;
        let slot = share.then_some(usize::from(styled));
        if share
            && let Some(id) = current_shared
            && self.shared_pane_screen_read(styled) == Some(id)
        {
            return Some(PaneScreenReadStart::Join(id));
        }
        let id = self.screen_reads.latest.checked_add(1)?;
        self.screen_reads.latest = id;
        if let Some(slot) = slot {
            self.screen_reads.shared[slot] = Some(SharedRead {
                id,
                epoch: fence.epoch,
            });
        }
        Some(PaneScreenReadStart::Capture(PaneScreenRead {
            fence,
            id,
            slot,
        }))
    }

    /// Only the matching read can free its share slot. A reset or a newer
    /// capture can supersede it before the underlying I/O returns.
    pub fn finish_pane_screen_read(
        &mut self,
        read: &mut PaneScreenRead,
        transport_current: bool,
    ) -> bool {
        if !read.fence.belongs_to(self) {
            return false;
        }
        let current = read.fence.settle(self, transport_current);
        let shared_current = read
            .slot
            .is_none_or(|slot| self.release_shared_screen_read(slot, read.id));
        current && shared_current && read.id > self.screen_reads.discarded_through
    }

    fn release_shared_screen_read(&mut self, slot: usize, id: u32) -> bool {
        let entry = &mut self.screen_reads.shared[slot];
        if entry.is_some_and(|entry| entry.id == id) {
            *entry = None;
            true
        } else {
            false
        }
    }

    pub fn discard_pane_screen_reads(&mut self) {
        self.screen_reads.discarded_through = self.screen_reads.latest;
        self.screen_reads.shared.fill(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::PanePlacement;

    fn terminal() -> SessionTerminal {
        SessionTerminal::new(PanePlacement::Worker, false, false, false)
    }

    fn start(terminal: &mut SessionTerminal, share: bool, styled: bool) -> PaneScreenRead {
        match terminal
            .begin_pane_screen_read(share, styled, None)
            .unwrap()
        {
            PaneScreenReadStart::Capture(read) => read,
            PaneScreenReadStart::Join(_) => panic!("No shared transport was supplied"),
        }
    }

    #[test]
    fn shares_only_the_matching_current_capture_and_preserves_a_fresh_capture() {
        let mut terminal = terminal();
        let mut plain = start(&mut terminal, true, false);
        let mut fresh = start(&mut terminal, false, false);
        assert_eq!(terminal.shared_pane_screen_read(false), Some(plain.id()));
        assert_eq!(terminal.shared_pane_screen_read(true), None);
        assert!(matches!(
            terminal.begin_pane_screen_read(true, false, Some(plain.id())),
            Some(PaneScreenReadStart::Join(id)) if id == plain.id()
        ));
        let mut styled = start(&mut terminal, true, true);
        assert!(terminal.finish_pane_screen_read(&mut fresh, true));
        assert!(terminal.finish_pane_screen_read(&mut styled, true));
        assert_eq!(terminal.shared_pane_screen_read(false), Some(plain.id()));
        assert!(terminal.finish_pane_screen_read(&mut plain, true));
        assert!(!terminal.finish_pane_screen_read(&mut plain, true));
    }

    #[test]
    fn stale_completion_cannot_remove_a_replacement_or_publish_after_reset() {
        let mut terminal = terminal();
        let mut older = start(&mut terminal, true, false);
        let mut fresh = start(&mut terminal, false, false);
        assert!(terminal.pane_screen_read_current(&older));
        assert!(!self::terminal().owns_pane_screen_read(&older));
        terminal.discard_pane_screen_reads();
        let mut replacement = start(&mut terminal, true, false);
        assert!(!terminal.pane_screen_read_current(&older));
        assert!(!terminal.pane_screen_read_current(&fresh));
        assert!(terminal.pane_screen_read_current(&replacement));
        assert!(!terminal.finish_pane_screen_read(&mut older, true));
        assert!(!terminal.finish_pane_screen_read(&mut fresh, true));
        assert_eq!(
            terminal.shared_pane_screen_read(false),
            Some(replacement.id())
        );
        assert!(terminal.finish_pane_screen_read(&mut replacement, true));
    }

    #[test]
    fn captures_can_run_during_startup_but_cannot_cross_pane_epochs() {
        let mut terminal = terminal();
        let mut older = start(&mut terminal, true, false);
        let launch = terminal.begin_lifecycle().unwrap();
        assert_eq!(terminal.shared_pane_screen_read(false), None);
        let mut during_launch = start(&mut terminal, true, false);
        assert!(!terminal.finish_pane_screen_read(&mut older, true));
        assert!(!self::terminal().finish_pane_screen_read(&mut during_launch, true));
        assert!(terminal.finish_lifecycle(&launch, 1.));
        assert!(terminal.finish_pane_screen_read(&mut during_launch, true));
        let mut before_close = start(&mut terminal, true, false);
        terminal.mark_closing(true);
        terminal.mark_closing(false);
        assert!(!terminal.finish_pane_screen_read(&mut before_close, true));
    }
}
