use super::{DEADLINE, PANE_IDENTITY, PaneOutput};
use std::collections::VecDeque;
use tokio::{io::AsyncWriteExt, time::timeout};

const HISTORY_ROWS: u32 = 1_000;
const HISTORY_BYTES: usize = 1024 * 1024;

impl PaneOutput {
    /// Capture scrollback on the output client's own command queue. Output before
    /// the capture belongs to the snapshot, while later events stay in the feed.
    pub async fn history(&mut self) -> Option<Vec<u8>> {
        timeout(DEADLINE, self.read_history()).await.ok()?
    }

    async fn read_history(&mut self) -> Option<Vec<u8>> {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).ok()?;
        let nonce = format!("{:032x}", u128::from_be_bytes(nonce));
        let start = format!("reverie-history-start-{nonce} ");
        let end = format!("reverie-history-end-{nonce} ");
        let command = format!(
            "display-message -p '{start}{PANE_IDENTITY}' ; capture-pane -p -e -J -S -{HISTORY_ROWS} ; display-message -p '{end}{PANE_IDENTITY}'\n"
        );
        self.control
            .write
            .write_all(command.as_bytes())
            .await
            .ok()?;
        self.history_start(&start).await?;
        self.pending.clear();
        self.history_tail(&end).await
    }

    async fn history_start(&mut self, marker: &str) -> Option<()> {
        loop {
            let line = self.control.line().await?;
            if let Some(identity) = line.strip_prefix(marker.as_bytes()) {
                return (identity == self.stamp).then_some(());
            }
            if line.starts_with(b"%exit") || line.starts_with(b"%error ") {
                return None;
            }
        }
    }

    async fn history_tail(&mut self, marker: &str) -> Option<Vec<u8>> {
        self.control.line().await?.strip_prefix(b"%end ")?;
        let capture = self
            .control
            .line()
            .await?
            .strip_prefix(b"%begin ")?
            .to_vec();
        let mut tail = Tail::default();
        loop {
            let line = self.control.line().await?;
            if let Some(identity) = line.strip_prefix(marker.as_bytes()) {
                (identity == self.stamp).then_some(())?;
                break;
            }
            // The private markers frame the entire capture. A pane can print
            // strings such as %output or %end, so interior lines are just data.
            tail.push(line);
        }
        let header = tail.pop()?.strip_prefix(b"%begin ")?.to_vec();
        if tail.pop()?.strip_prefix(b"%end ")? != capture
            || self.control.line().await?.strip_prefix(b"%end ")? != header
        {
            return None;
        }
        Some(tail.bytes())
    }
}

#[derive(Default)]
struct Tail {
    lines: VecDeque<Vec<u8>>,
    size: usize,
}

impl Tail {
    fn push(&mut self, line: &[u8]) {
        self.size += line.len() + 1;
        self.lines.push_back(line.to_vec());
        while self.size > HISTORY_BYTES {
            let Some(first) = self.lines.pop_front() else {
                break;
            };
            self.size -= first.len() + 1;
        }
    }

    fn pop(&mut self) -> Option<Vec<u8>> {
        let line = self.lines.pop_back()?;
        self.size -= line.len() + 1;
        Some(line)
    }

    fn bytes(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.size);
        for line in self.lines {
            bytes.extend(line);
            bytes.push(b'\n');
        }
        bytes
    }
}
