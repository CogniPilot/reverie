//! Read one pane's output through a read-only tmux control client.
use super::pane_capture::{PANE_IDENTITY, RegisteredPane};
use crate::tmux_client::{DEADLINE, command};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    time::timeout,
};

const IDLE: Duration = Duration::from_secs(2);
const LIMIT: usize = 256 * 1024;
const MARKER: &[u8] = b"reverie-pane ";

mod history;

/// Owns only the control client. Dropping it leaves the pane and tmux server running.
pub struct PaneOutput {
    control: Control,
    stamp: Vec<u8>,
    pane: Vec<u8>,
    pending: Vec<u8>,
}

struct Control {
    _child: Child,
    write: ChildStdin,
    read: BufReader<ChildStdout>,
    line: Vec<u8>,
}

impl PaneOutput {
    pub async fn open(socket: &str, pane: &RegisteredPane) -> Option<Self> {
        let (name, _, _) = pane.guard()?;
        let control = Control::attach(socket, name)?;
        timeout(DEADLINE, Self::checked(control, pane.identity()))
            .await
            .ok()?
    }

    async fn checked(mut control: Control, expected: &[u8]) -> Option<Self> {
        control.ask().await?;
        let stamp = loop {
            let line = control.line().await?;
            if let Some(stamp) = line.strip_prefix(MARKER) {
                break stamp.to_vec();
            }
            if line.starts_with(b"%error ") || line.starts_with(b"%exit") {
                return None;
            }
        };
        if stamp != expected {
            return None;
        }
        let pane = stamp.split(|byte| *byte == b' ').nth(3)?.to_vec();
        Some(Self {
            stamp,
            control,
            pane,
            pending: Vec::new(),
        })
    }

    /// Empty output is an idle check. Loss of custody or protocol failure ends the stream.
    pub async fn next_batch(&mut self) -> Option<Vec<u8>> {
        if self.pending.is_empty() {
            timeout(IDLE, self.read_output())
                .await
                .unwrap_or(Some(()))?;
        }
        let verified = std::mem::take(&mut self.pending);
        timeout(DEADLINE, self.confirm()).await.ok()??;
        Some(verified)
    }

    async fn read_output(&mut self) -> Option<()> {
        loop {
            let line = self.control.line().await?;
            append_output(line, &self.pane, &mut self.pending)?;
            // Process an already-buffered burst together before asking tmux to confirm it.
            if !self.pending.is_empty() && !self.control.read.buffer().contains(&b'\n') {
                return Some(());
            }
        }
    }

    async fn confirm(&mut self) -> Option<()> {
        self.control.ask().await?;
        loop {
            let line = self.control.line().await?;
            if let Some(stamp) = line.strip_prefix(MARKER) {
                return (stamp == self.stamp).then_some(());
            }
            // Output queued while the command was in flight belongs to the next check.
            append_output(line, &self.pane, &mut self.pending)?;
        }
    }
}

impl Control {
    fn attach(socket: &str, name: &str) -> Option<Self> {
        let mut child = command(socket)?
            .args([
                "-C",
                "attach-session",
                "-E",
                "-r",
                "-f",
                "ignore-size",
                "-t",
            ])
            .arg(format!("={name}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Self {
            write: child.stdin.take()?,
            read: BufReader::new(child.stdout.take()?),
            _child: child,
            line: Vec::new(),
        })
    }

    async fn ask(&mut self) -> Option<()> {
        let command = format!("display-message -p 'reverie-pane {PANE_IDENTITY}'\n");
        self.write.write_all(command.as_bytes()).await.ok()
    }

    async fn line(&mut self) -> Option<&[u8]> {
        if self.line.ends_with(b"\n") {
            self.line.clear();
        }
        let remaining = LIMIT.checked_sub(self.line.len())?;
        (&mut self.read)
            .take(remaining as u64)
            .read_until(b'\n', &mut self.line)
            .await
            .ok()?;
        self.line.strip_suffix(b"\n")
    }
}

fn append_output(line: &[u8], pane: &[u8], pending: &mut Vec<u8>) -> Option<()> {
    if [
        b"%error ".as_slice(),
        b"%exit",
        b"%session-changed ",
        b"%session-renamed ",
    ]
    .into_iter()
    .any(|prefix| line.starts_with(prefix))
    {
        return None;
    }
    let Some(output) = line.strip_prefix(b"%output ") else {
        return Some(());
    };
    let split = output.iter().position(|byte| *byte == b' ')?;
    if &output[..split] != pane {
        return Some(());
    }
    let output = &output[split + 1..];
    if output.len() > LIMIT - pending.len() {
        return None;
    }
    unescape(output, pending)
}

fn unescape(mut input: &[u8], bytes: &mut Vec<u8>) -> Option<()> {
    while let Some((&first, rest)) = input.split_first() {
        input = rest;
        if first == b'\\' {
            let [high, middle, low] = *rest.first_chunk::<3>()?;
            if !(b'0'..=b'3').contains(&high)
                || [middle, low].iter().any(|&v| !(b'0'..=b'7').contains(&v))
            {
                return None;
            }
            bytes.push((high - b'0') * 64 + (middle - b'0') * 8 + (low - b'0'));
            input = &rest[3..];
        } else {
            bytes.push(first);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_only_the_checked_pane_and_rejects_truncated_or_invalid_records() {
        let mut output = Vec::new();
        assert_eq!(
            append_output(b"%output %12 other", b"%1", &mut output),
            Some(())
        );
        assert!(output.is_empty());
        assert_eq!(
            append_output(
                br"%output %1 \033[2Jemoji\360\237\231\202\134\377\015",
                b"%1",
                &mut output
            ),
            Some(())
        );
        assert_eq!(output, b"\x1b[2Jemoji\xf0\x9f\x99\x82\\\xff\r");
        for line in [
            br"%output %1 \40".as_slice(),
            br"%output %1 \888",
            b"%exit",
            b"%session-changed $2 switched",
        ] {
            assert_eq!(append_output(line, b"%1", &mut Vec::new()), None);
        }
    }
}
