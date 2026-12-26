//! Tool expiry and coalesced publication use the same monotonic clock.
use super::Observer;

const UPDATE_DELAY_MS: f64 = 50.0;

impl Observer {
    pub(super) fn schedule_update(&mut self, monotonic: f64) {
        self.update_at = Some(monotonic + UPDATE_DELAY_MS);
    }

    pub fn next_deadline(&self) -> Option<f64> {
        self.update_at
            .into_iter()
            .chain(self.tools.values().filter_map(|tool| tool.expires_at))
            .min_by(f64::total_cmp)
    }

    pub fn poll_update(&mut self, monotonic: f64) -> bool {
        let before = self.tools.len();
        self.tools
            .retain(|_, tool| tool.expires_at.is_none_or(|at| monotonic < at));
        if self.tools.len() != before {
            self.schedule_update(monotonic);
        }
        if self.update_at.is_some_and(|at| monotonic >= at) {
            self.update_at = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::Observer;

    fn observer() -> Observer {
        Observer::new(
            "/project".encode_utf16().collect(),
            "/home/user".encode_utf16().collect(),
        )
    }

    #[test]
    fn new_output_defers_publication_without_extending_expiry() {
        let mut observer = observer();
        let feed = |observer: &mut Observer, line: &str, monotonic: f64, id: &str| {
            observer.feed(
                &line.encode_utf16().collect::<Vec<_>>(),
                true,
                123.0,
                monotonic,
                || Some(id.into()),
            )
        };
        assert_eq!(
            feed(&mut observer, "tail -f /tmp/a.log\n", 0.0, "one").len(),
            1
        );
        assert_eq!(
            feed(&mut observer, "head /tmp/b.log\n", 40.0, "two").len(),
            1
        );
        assert_eq!(observer.next_deadline(), Some(90.0));
        assert!(!observer.poll_update(50.0));
        assert!(observer.poll_update(90.0));
        assert_eq!(observer.next_deadline(), Some(30_000.0));
        assert!(!observer.poll_update(30_000.0));
        assert_eq!(observer.tools().count(), 1);
        assert!(!observer.poll_update(30_040.0));
        assert_eq!(observer.tools().count(), 0);
        assert!(observer.poll_update(30_090.0));
        assert_eq!(observer.next_deadline(), None);
    }

    #[test]
    fn clearing_a_session_cancels_its_unpublished_tools_and_expiry() {
        let mut observer = observer();
        observer.feed(
            &"tail -f /tmp/a.log\n".encode_utf16().collect::<Vec<_>>(),
            true,
            123.0,
            0.0,
            || Some("old".into()),
        );
        observer.clear();
        assert_eq!(observer.next_deadline(), None);
        assert!(!observer.poll_update(30_050.0));
        assert_eq!(observer.tools().count(), 0);
    }
}
