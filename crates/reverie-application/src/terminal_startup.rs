//! Readiness waits over an owner's terminal recording.

use reverie_contracts::terminal_lane_v1::Refusal;
use reverie_core::terminal_buffer::TerminalBuffer;
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{Instant, timeout_at},
};

const DEADLINE: Duration = Duration::from_secs(5);

pub struct ClaudeStartup<K>(Option<Attempt<K>>);

struct Attempt<K> {
    key: K,
    deadline: Instant,
    changes: watch::Sender<()>,
    claimed: bool,
}

impl<K> Default for ClaudeStartup<K> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K: Eq> ClaudeStartup<K> {
    pub fn arm(&mut self, key: K) {
        self.0 = Some(Attempt {
            key,
            deadline: Instant::now() + DEADLINE,
            changes: watch::channel(()).0,
            claimed: false,
        });
    }

    pub fn changed(&self) {
        if let Some(attempt) = &self.0 {
            let _ = attempt.changes.send(());
        }
    }

    pub fn cancel(&mut self, key: &K) {
        if self.0.as_ref().is_some_and(|attempt| &attempt.key == key) {
            self.0 = None;
        }
    }

    pub fn claim(&mut self, key: &K) -> Result<StartupWatch, Refusal> {
        let attempt = self
            .0
            .as_mut()
            .filter(|attempt| &attempt.key == key)
            .ok_or(Refusal::REPLACED)?;
        if attempt.claimed {
            return Err(Refusal::BUSY);
        }
        attempt.claimed = true;
        Ok(StartupWatch {
            deadline: attempt.deadline,
            changes: attempt.changes.subscribe(),
        })
    }

    /// Run while holding the recording owner. A staged write postpones trimming.
    pub fn poll(
        &self,
        key: &K,
        buffer: Option<&mut TerminalBuffer>,
    ) -> Result<Option<bool>, Refusal> {
        let attempt = self
            .0
            .as_ref()
            .filter(|attempt| &attempt.key == key && attempt.claimed)
            .ok_or(Refusal::REPLACED)?;
        if Instant::now() >= attempt.deadline {
            return Ok(Some(false));
        }
        Ok(buffer
            .is_some_and(TerminalBuffer::trim_claude_startup)
            .then_some(true))
    }
}

pub struct StartupWatch {
    deadline: Instant,
    changes: watch::Receiver<()>,
}

impl StartupWatch {
    /// Clean up this exact attempt on completion, refusal or task cancellation.
    pub async fn wait(
        mut self,
        mut inspect: impl FnMut() -> Result<Option<bool>, Refusal>,
        cancel: impl FnOnce(),
    ) -> Result<bool, Refusal> {
        let _cancel = Cancel(Some(cancel));
        loop {
            if let Some(ready) = inspect()? {
                return Ok(ready);
            }
            match timeout_at(self.deadline, self.changes.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Err(Refusal::REPLACED),
                Err(_) => return Ok(false),
            }
        }
    }
}

struct Cancel<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for Cancel<F> {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[tokio::test]
    async fn deadline_releases_the_wait_without_trimming_late_output() {
        let startup = RefCell::new(ClaudeStartup::default());
        startup.borrow_mut().arm(1);
        startup.borrow_mut().0.as_mut().unwrap().deadline =
            Instant::now() + Duration::from_millis(10);
        let watch = startup.borrow_mut().claim(&1).unwrap();
        assert_eq!(
            watch
                .wait(
                    || startup.borrow().poll(&1, None),
                    || startup.borrow_mut().cancel(&1)
                )
                .await,
            Ok(false),
        );
        let mut buffer = TerminalBuffer::new(40, 20);
        let output: Vec<_> = " ❯".encode_utf16().collect();
        buffer.append(&output);
        assert_eq!(
            startup.borrow().poll(&1, Some(&mut buffer)),
            Err(Refusal::REPLACED)
        );
        assert_eq!(buffer.tail(40), output);
    }
}
