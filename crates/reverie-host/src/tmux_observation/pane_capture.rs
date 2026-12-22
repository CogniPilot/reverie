//! Capture a pane without sending input or acquiring custody of its process.
use super::pane_replay::{self, ReplayMode};
use super::{DIAGNOSTIC_BYTES, LIMIT_BYTES, ReadError, run};
use crate::tmux_client::pane_digits;
use crate::worker_pool::directory::{bounded_path, process_start};
use reverie_contracts::tmux_panes::{GEOMETRY_FORMAT, PaneGeometry, geometry};
use reverie_core::terminal_reconcile::local_name_fragment;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, sync::Arc};
use tokio::sync::Semaphore;

const MAX_CONCURRENT_FRAMES: usize = 4;
const MAX_CONSUMER_BYTES: usize = 128 * 1024 * 1024;
// Raw replay includes SGR overhead before the consumer applies its byte cap.
const HISTORY_SLACK_BYTES: usize = 8 * 1024 * 1024;
pub(super) const PANE_IDENTITY: &str =
    "#{pid} #{session_id} #{window_id} #{pane_id} #{pane_pid} #{pane_dead} #{session_name}";

pub(super) struct ExpectedPane<'a> {
    pub(super) name: &'a str,
    pub(super) pid: i32,
}

pub struct PaneFrame {
    pub geometry: Option<PaneGeometry>,
    pub text: String,
}

/// Process and tmux identity of an observed local pane. This carries no effect authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisteredPane {
    stamp: Vec<u8>,
    processes: PaneProcesses,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PaneProcesses {
    server_start: String,
    pane_start: String,
    boot: String,
}

impl RegisteredPane {
    pub(super) fn identity(&self) -> &[u8] {
        &self.stamp
    }

    pub(crate) fn guard(&self) -> Option<(&str, &str, String)> {
        let text = std::str::from_utf8(&self.stamp).ok()?;
        let mut fields = text.split(' ');
        let window = fields.nth(2)?;
        let name = fields.next_back()?;
        Some((name, window, format!("#{{==:{PANE_IDENTITY},{text}}}")))
    }

    pub fn receipt_subject(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        for field in [
            self.stamp.as_slice(),
            self.processes.server_start.as_bytes(),
            self.processes.pane_start.as_bytes(),
            self.processes.boot.as_bytes(),
        ] {
            digest.update((field.len() as u64).to_be_bytes());
            digest.update(field);
        }
        digest.finalize().into()
    }

    /// The capture itself brackets the tmux stamp. Check that the OS processes
    /// behind that stamp still have their original incarnations.
    pub async fn processes_current(&self) -> bool {
        process_witness(&self.stamp).await.as_ref() == Some(&self.processes)
    }
}

pub async fn registered_live_pane(socket: &str, name: &str, pid: i32) -> Option<RegisteredPane> {
    local_name_fragment(name)?;
    if pid <= 0 {
        return None;
    }
    let target = format!("={name}:");
    let stamp = read_identity(socket, &target).await?;
    if !matches_identity(&ExpectedPane { name, pid }, &stamp) {
        return None;
    }
    let processes = process_witness(&stamp).await?;
    (stamp == read_identity(socket, &target).await?).then_some(RegisteredPane { stamp, processes })
}

async fn process_witness(stamp: &[u8]) -> Option<PaneProcesses> {
    let mut fields = std::str::from_utf8(stamp).ok()?.split(' ');
    let server = fields.next()?.parse::<u32>().ok()?;
    let pane = fields.nth(3)?.parse::<u32>().ok()?;
    tokio::task::spawn_blocking(move || {
        Some(PaneProcesses {
            server_start: process_start(server).ok()?,
            pane_start: process_start(pane).ok()?,
            boot: bounded_path("/proc/sys/kernel/random/boot_id", 64).ok()?,
        })
    })
    .await
    .ok()?
}

pub(super) async fn read_identity(socket: &str, target: &str) -> Option<Vec<u8>> {
    let args = ["display-message", "-p", "-t", target, PANE_IDENTITY];
    let output = run(socket, &args, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES)
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.bytes.strip_suffix(b"\n")?.to_vec())
}

pub struct PaneCaptures {
    permits: Arc<Semaphore>,
}

impl Default for PaneCaptures {
    fn default() -> Self {
        Self {
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_FRAMES)),
        }
    }
}

impl PaneCaptures {
    pub async fn replay(
        &self,
        socket: &str,
        mux_name: &str,
        pane: Option<&str>,
        mode: ReplayMode,
    ) -> Option<PaneFrame> {
        self.replay_target(socket, target(mux_name, pane)?, mode, None)
            .await
    }

    /// Compare custody observations from both ends of one tmux command queue.
    /// An exact session target cannot silently become a similarly named pane.
    pub async fn replay_registered(
        &self,
        socket: &str,
        pane: &RegisteredPane,
        mode: ReplayMode,
    ) -> Option<PaneFrame> {
        let (name, _, _) = pane.guard()?;
        self.replay_target(socket, format!("={name}:"), mode, Some(&pane.stamp))
            .await
    }

    /// Keep the raw styles and cursor coordinates for composer verification.
    pub async fn composer_screen(&self, socket: &str, pane: &RegisteredPane) -> Option<PaneFrame> {
        self.registered_screen(socket, pane, true).await
    }

    /// Read a live pane's screen with the pane identity verified on both sides of the capture.
    pub async fn registered_screen(
        &self,
        socket: &str,
        pane: &RegisteredPane,
        escapes: bool,
    ) -> Option<PaneFrame> {
        let (name, _, _) = pane.guard()?;
        let _permit = self.permits.clone().try_acquire_owned().ok()?;
        Self::frame(
            socket,
            &format!("={name}:"),
            &ReplayMode::Visible,
            Some(&pane.stamp),
            escapes,
        )
        .await
    }

    async fn replay_target(
        &self,
        socket: &str,
        target: String,
        mode: ReplayMode,
        expected: Option<&[u8]>,
    ) -> Option<PaneFrame> {
        let permit = self.permits.clone().try_acquire_owned().ok()?;
        let frame = Self::frame(socket, &target, &mode, expected, true).await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            pane_replay::render(frame, mode)
        })
        .await
        .ok()
    }

    async fn frame(
        socket: &str,
        target: &str,
        mode: &ReplayMode,
        expected: Option<&[u8]>,
        escapes: bool,
    ) -> Option<PaneFrame> {
        let header = if expected.is_some() {
            Cow::Owned(format!("{PANE_IDENTITY}|{GEOMETRY_FORMAT}"))
        } else {
            Cow::Borrowed(GEOMETRY_FORMAT)
        };
        let mut args = vec![
            "display-message",
            "-p",
            "-t",
            target,
            header.as_ref(),
            ";",
            "capture-pane",
            "-p",
            "-t",
            target,
        ];
        if escapes {
            args.push("-e");
        }
        let first_row;
        let limit = match mode {
            ReplayMode::Visible => LIMIT_BYTES,
            ReplayMode::Scrollback {
                lines,
                max_bytes,
                remote,
            } => {
                first_row = if *lines == 0 || remote.is_some() {
                    String::from("0")
                } else {
                    format!("-{lines}")
                };
                args.extend(["-J", "-S", &first_row]);
                (*max_bytes as usize).min(MAX_CONSUMER_BYTES) + HISTORY_SLACK_BYTES
            }
        };
        if expected.is_some() {
            args.extend([";", "display-message", "-p", "-t", target, PANE_IDENTITY]);
        }
        let output = match run(socket, &args, limit, limit).await {
            Ok(output) if output.status.success() => output,
            Err(ReadError::StdoutOverflow | ReadError::StderrOverflow) => {
                eprintln!(
                    "Reverie terminal capture exceeded its byte limit. Using retained history when available"
                );
                return None;
            }
            _ => return None,
        };
        let (header, text) = split_line(&output.bytes)?;
        let (header, text) = match expected {
            Some(expected) => checked_frame(expected, header, text)?,
            None => (header, text),
        };
        Some(PaneFrame {
            geometry: std::str::from_utf8(header).ok().and_then(geometry),
            text: String::from_utf8_lossy(text).into_owned(),
        })
    }
}

fn split_line(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let newline = bytes.iter().position(|byte| *byte == b'\n')?;
    Some((&bytes[..newline], &bytes[newline + 1..]))
}

fn checked_frame<'a>(
    expected: &[u8],
    header: &'a [u8],
    body: &'a [u8],
) -> Option<(&'a [u8], &'a [u8])> {
    let separator = header.iter().position(|byte| *byte == b'|')?;
    let identity = &header[..separator];
    let tail = body.strip_suffix(b"\n")?;
    let newline = tail.iter().rposition(|byte| *byte == b'\n')?;
    if identity != &tail[newline + 1..] || identity != expected {
        return None;
    }
    Some((&header[separator + 1..], &body[..newline + 1]))
}

pub(super) fn matches_identity(expected: &ExpectedPane<'_>, stamp: &[u8]) -> bool {
    matches_pane_state(expected, stamp, "0")
}

pub(super) fn matches_pane_state(expected: &ExpectedPane<'_>, stamp: &[u8], dead: &str) -> bool {
    let Ok(stamp) = std::str::from_utf8(stamp) else {
        return false;
    };
    let parts: Vec<_> = stamp.split(' ').take(8).collect();
    let [server, session, window, pane, pid, state, name] = parts.as_slice() else {
        return false;
    };
    *state == dead
        && *name == expected.name
        && pid.parse::<i32>() == Ok(expected.pid)
        && server.parse::<i32>().is_ok_and(|pid| pid > 0)
        && [(*session, '$'), (*window, '@'), (*pane, '%')]
            .into_iter()
            .all(|(id, prefix)| {
                id.strip_prefix(prefix)
                    .is_some_and(|digits| pane_digits(digits) == Some(digits))
            })
}

pub async fn capture_text(
    socket: &str,
    mux_name: &str,
    pane: Option<&str>,
    escapes: bool,
) -> Option<String> {
    let target = target(mux_name, pane)?;
    let mut args = vec!["capture-pane", "-p", "-t", target.as_str()];
    if escapes {
        args.push("-e");
    }
    let output = run(socket, &args, LIMIT_BYTES, LIMIT_BYTES).await.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.bytes).into_owned())
}

fn target(mux_name: &str, pane: Option<&str>) -> Option<String> {
    local_name_fragment(mux_name)?;
    let Some(pane) = pane.filter(|pane| *pane != "active") else {
        return Some(mux_name.to_owned());
    };
    pane_digits(pane)?;
    Some(format!("{mux_name}.{pane}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tmux_observation::tests::Fixture;
    use std::{process::Command, time::Duration};
    use tokio::time::{sleep, timeout};

    #[test]
    fn targets_keep_the_same_session_and_pane_selector() {
        assert_eq!(
            target("reverie-abcd", None).as_deref(),
            Some("reverie-abcd")
        );
        assert_eq!(
            target("reverie-abcd", Some("active")).as_deref(),
            Some("reverie-abcd")
        );
        assert_eq!(
            target("reverie-abcd", Some("%12")).as_deref(),
            Some("reverie-abcd.%12")
        );
        assert_eq!(
            target("reverie-abcd", Some("0")).as_deref(),
            Some("reverie-abcd.0")
        );
        assert!(target("reverie-abcd", Some("other:0")).is_none());
        assert!(target("another-office", Some("%12")).is_none());
    }

    #[test]
    fn a_registered_frame_requires_the_same_live_identity_at_both_ends() {
        let exact = b"20 $1 @1 %1 160 0 reverie-a";
        let header = b"20 $1 @1 %1 160 0 reverie-a|1 2 80 20 0 0";
        let output = b"hello\n20 $1 @1 %1 160 0 reverie-a\n";
        assert_eq!(
            checked_frame(exact, header, output),
            Some((b"1 2 80 20 0 0".as_slice(), b"hello\n".as_slice()))
        );
        for changed in [
            b"hello\n21 $1 @1 %1 160 0 reverie-a\n".as_slice(),
            b"hello\n20 $1 @1 %1 161 0 reverie-a\n",
            b"hello\n20 $1 @1 %2 160 0 reverie-a\n",
            b"hello\n20 $1 @1 %1 160 1 reverie-a\n",
            b"hello\n20 $1 @1 %1 160 0 reverie-ab\n",
            b"hello\n",
        ] {
            assert!(checked_frame(exact, header, changed).is_none());
        }
        let other_window = b"20 $1 @2 %1 160 0 reverie-a|1 2 80 20 0 0";
        let other_output = b"hello\n20 $1 @2 %1 160 0 reverie-a\n";
        assert!(checked_frame(exact, other_window, other_output).is_none());
    }

    #[tokio::test]
    async fn private_pane_preserves_styles_geometry_and_the_selected_history_window() {
        if Command::new("tmux").arg("-V").output().is_err() {
            return;
        }
        let fixture = ready_pane().await;
        let socket = &fixture.0;
        let captures = PaneCaptures::default();
        let text = capture_text(socket, "reverie-abcd", None, false)
            .await
            .unwrap();
        assert!(text.contains("fixture-ready"));
        assert!(!text.contains('\x1b'));
        assert!(
            capture_text(socket, "reverie-abcd", Some("0"), true)
                .await
                .unwrap()
                .contains("\x1b[31mfixture-ready")
        );

        let visible = captures
            .replay(socket, "reverie-abcd", None, ReplayMode::Visible)
            .await
            .unwrap();
        assert!(visible.text.contains("\x1b[31mfixture-ready"));
        assert!(!visible.text.contains("fixture-line-001"));
        let geometry = visible.geometry.unwrap();
        assert_eq!((geometry.cols, geometry.rows), (80, 12));
        assert!(geometry.history_lines.unwrap() >= 50);
        assert_eq!(geometry.alternate_on, Some(false));

        let capture = |lines| {
            captures.replay(
                socket,
                "reverie-abcd",
                None,
                ReplayMode::Scrollback {
                    lines,
                    max_bytes: 100_000,
                    remote: None,
                },
            )
        };
        let scrollback = capture(100).await.unwrap();
        assert!(scrollback.text.contains("fixture-line-001"));
        assert!(scrollback.text.contains("fixture-line-002\r\n"));
        assert_eq!(scrollback.geometry.as_ref(), Some(&geometry));
        let frame_only = capture(0).await.unwrap();
        assert!(!frame_only.text.contains("fixture-line-001"));
        assert_eq!(frame_only.geometry.as_ref(), Some(&geometry));

        let remote = captures
            .replay(
                socket,
                "reverie-abcd",
                None,
                ReplayMode::Scrollback {
                    lines: 100,
                    max_bytes: 100_000,
                    remote: Some(crate::tmux_observation::RemotePaneHistory {
                        scrollback: "different history\n".into(),
                        screen: None,
                    }),
                },
            )
            .await
            .unwrap();
        assert!(remote.text.starts_with("different history\x1b[0m\r\n"));
        assert!(!remote.text.contains("fixture-line-001"));

        let all = captures
            .permits
            .acquire_many(MAX_CONCURRENT_FRAMES as u32)
            .await
            .unwrap();
        assert!(capture(100).await.is_none());
        drop(all);
        assert_eq!(
            run(
                socket,
                &["capture-pane", "-p", "-t", "reverie-abcd"],
                16,
                LIMIT_BYTES
            )
            .await
            .err(),
            Some(ReadError::StdoutOverflow),
        );
        assert!(
            capture(100).await.is_some(),
            "A capped read cannot stop the pane"
        );
    }

    async fn ready_pane() -> Fixture {
        let fixture = Fixture::new();
        assert!(fixture.command().args([
            "new-session", "-d", "-x", "80", "-y", "12", "-s", "reverie-abcd", "sh", "-c",
            "i=1; while [ \"$i\" -le 75 ]; do printf 'fixture-line-%03d\\n' \"$i\"; i=$((i+1)); done; printf '\\033[31mfixture-ready\\033[0m\\n'; exec sleep 15",
        ]).status().unwrap().success());
        timeout(Duration::from_secs(3), async {
            while !capture_text(&fixture.0, "reverie-abcd", None, false)
                .await
                .is_some_and(|text| text.contains("fixture-ready"))
            {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        fixture
    }
}
