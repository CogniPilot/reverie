//! Bounded tmux effects for admitted terminal input.
pub use crate::tmux_client::{EffectOutcome as InputOutcome, IssuedCommand as IssuedInput};
use crate::tmux_client::{command, escape_tmux_separator, guarded_args, issue, pane_digits};
use crate::tmux_observation::RegisteredPane;
use reverie_contracts::terminal_api::valid_input_operation_id;
use reverie_contracts::terminal_lane_v1::Newline;
use reverie_contracts::tmux_panes::PaneGeometry;
use reverie_core::terminal_reconcile::local_name_fragment;

const MAX_TEAMMATE_ENTERS: usize = 32;
const MAX_STAGED_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferName(String);

impl BufferName {
    pub fn for_receipt(operation_id: &str) -> Option<Self> {
        valid_input_operation_id(operation_id).then(|| Self(format!("reverie-{operation_id}")))
    }

    pub fn parse(name: String) -> Option<Self> {
        let suffix = name.strip_prefix("reverie-")?;
        (suffix.len() == 12
            && suffix
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
        .then_some(Self(name))
    }
}

/// Withdraw the old paste token and observe its absence without reading buffer contents.
pub async fn revoke_staged_input(socket: &str, buffer: &BufferName) -> bool {
    if let Some(effect) = start_at(socket, "", None, Input::Discard(buffer.clone())) {
        let _ = effect.confirmed().await;
    }
    crate::tmux_observation::buffer_absent(socket, &buffer.0).await
}

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Literal(String),
    Enter,
    Escape,
    Newline(Newline),
    Stage(BufferName, String),
    Paste(BufferName),
    RawPaste(BufferName),
    Discard(BufferName),
}

impl Input {
    fn targets_pane(&self) -> bool {
        !matches!(self, Self::Stage(..) | Self::Discard(_))
    }
}

/// Start one checked terminal effect before yielding back to the caller's event loop.
pub fn start(socket: &str, mux_name: &str, pid: i32, input: Input) -> Option<IssuedInput> {
    local_name_fragment(mux_name)?;
    if pid <= 0 {
        return None;
    }
    let target = format!("={mux_name}:");
    let check = format!("#{{&&:#{{==:#{{pane_pid}},{pid}}},#{{==:#{{pane_dead}},0}}}}");
    start_at(socket, &target, Some(&check), input)
}

/// Use the exact server, window and pane binding already verified by the Office.
pub fn start_registered(socket: &str, pane: &RegisteredPane, input: Input) -> Option<IssuedInput> {
    let (name, _, check) = pane.guard()?;
    start_at(socket, &format!("={name}:"), Some(&check), input)
}

/// Require the visible composer to retain its cursor and size through dispatch.
pub fn start_registered_at_composer(
    socket: &str,
    pane: &RegisteredPane,
    geometry: &PaneGeometry,
    input: Input,
) -> Option<IssuedInput> {
    let (name, _, identity) = pane.guard()?;
    let position = format!(
        "#{{==:#{{cursor_x}} #{{cursor_y}} #{{pane_width}} #{{pane_height}} #{{pane_in_mode}},{} {} {} {} 0}}",
        geometry.cursor_x, geometry.cursor_y, geometry.cols, geometry.rows
    );
    let check = format!("#{{&&:{identity},{position}}}");
    start_at(socket, &format!("={name}:"), Some(&check), input)
}

pub async fn write_teammate(socket: &str, mux_name: &str, pane: &str, input: &str) -> bool {
    let (Some(_), Some(pane), Some(keys)) = (
        local_name_fragment(mux_name),
        pane_digits(pane),
        teammate_keys(input),
    ) else {
        return false;
    };
    let target = format!("{mux_name}.%{pane}");
    for key in keys {
        let Some(effect) = start_at(socket, &target, None, key) else {
            return false;
        };
        if !effect.confirmed().await {
            return false;
        }
    }
    true
}

fn teammate_keys(input: &str) -> Option<Vec<Input>> {
    if input
        .bytes()
        .filter(|byte| *byte == b'\r')
        .take(MAX_TEAMMATE_ENTERS + 1)
        .count()
        > MAX_TEAMMATE_ENTERS
        || input.contains('\0')
    {
        return None;
    }
    let mut keys = Vec::new();
    for (index, line) in input.split('\r').enumerate() {
        if index > 0 {
            keys.push(Input::Enter);
        }
        let text = line.replace('\n', "");
        if !text.is_empty() {
            keys.push(Input::Literal(text));
        }
    }
    Some(keys)
}

fn start_at(socket: &str, target: &str, check: Option<&str>, input: Input) -> Option<IssuedInput> {
    let mut command = command(socket)?;
    let check = check.filter(|_| input.targets_pane());
    let (args, stdin) = prepare(check.is_none().then_some(target), input)?;
    let stdin = if let Some(check) = check {
        let action = quoted(&args) + " ; display-message -p pane-applied";
        let script = quoted(&guarded_args(target, check, &action)) + "\n";
        // Use stdin so quoting does not reduce the supported literal size at ARG_MAX.
        command.args(["source-file", "-"]);
        Some(script)
    } else {
        command.args(args.into_iter().map(escape_tmux_separator));
        stdin
    };
    issue(command, stdin, check.is_some())
}

fn prepare(target: Option<&str>, input: Input) -> Option<(Vec<String>, Option<String>)> {
    let mut args = Vec::new();
    let key = matches!(
        &input,
        Input::Literal(_) | Input::Enter | Input::Escape | Input::Newline(_)
    );
    let raw_paste = matches!(&input, Input::RawPaste(_));
    if key {
        args.push("send-keys".to_owned());
        add_target(&mut args, target);
    }
    match input {
        Input::Literal(text) => {
            if text.contains('\0') {
                return None;
            }
            args.extend(["-l".into(), "--".into(), text]);
        }
        Input::Enter => args.push("Enter".into()),
        Input::Escape => args.push("Escape".into()),
        Input::Newline(chord) => {
            let hex: &[&str] = match chord {
                Newline::LineFeed => &["-H", "0a"],
                Newline::EscEnter => &["-H", "1b", "0d"],
            };
            args.extend(hex.iter().copied().map(str::to_owned));
        }
        Input::Stage(buffer, text) => {
            if text.len() > MAX_STAGED_BYTES {
                return None;
            }
            args.extend(["load-buffer".into(), "-b".into(), buffer.0, "-".into()]);
            return Some((args, Some(text)));
        }
        Input::Paste(buffer) | Input::RawPaste(buffer) => {
            args.extend([
                "paste-buffer".into(),
                if raw_paste { "-r" } else { "-p" }.into(),
                "-d".into(),
                "-b".into(),
                buffer.0,
            ]);
            add_target(&mut args, target);
        }
        Input::Discard(buffer) => {
            args.extend(["delete-buffer".into(), "-b".into(), buffer.0]);
        }
    }
    Some((args, None))
}

fn add_target(args: &mut Vec<String>, target: Option<&str>) {
    if let Some(target) = target {
        args.extend(["-t".into(), target.into()]);
    }
}

fn quoted(args: &[impl AsRef<str>]) -> String {
    args.iter()
        .map(|arg| format!("'{}'", arg.as_ref().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tmux_observation::{capture_text, tests::Fixture};
    use std::process::Stdio;
    use tokio::time::{Instant, timeout_at};

    #[test]
    fn teammate_input_preserves_literal_chunks_and_orders_separate_enters() {
        let literal = |text: &str| Input::Literal(text.to_owned());
        assert_eq!(teammate_keys(" "), Some(vec![literal(" ")]));
        assert_eq!(teammate_keys("\r"), Some(vec![Input::Enter]));
        assert_eq!(teammate_keys("\n"), Some(Vec::new()));
        assert_eq!(
            teammate_keys("one\r\ntwo\r\rthree "),
            Some(vec![
                literal("one"),
                Input::Enter,
                literal("two"),
                Input::Enter,
                Input::Enter,
                literal("three ")
            ]),
        );
        assert!(teammate_keys(&"x\r".repeat(MAX_TEAMMATE_ENTERS + 1)).is_none());
        assert_eq!(
            teammate_keys(&"x\r".repeat(MAX_TEAMMATE_ENTERS))
                .unwrap()
                .len(),
            2 * MAX_TEAMMATE_ENTERS
        );
        assert_eq!(teammate_keys(&"x".repeat(65_536)).unwrap().len(), 1);
        assert!(teammate_keys("some text\r\0").is_none());
    }

    async fn wait_for_lines(socket: &str, name: &str, expected: &[(&str, usize)]) {
        loop {
            if let Some(screen) = capture_text(socket, name, None, false).await
                && expected.iter().all(|(expected, count)| {
                    screen.lines().filter(|line| line == expected).count() >= *count
                })
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    fn pane_pid(fixture: &Fixture, name: &str) -> i32 {
        let output = fixture
            .command()
            .stdout(Stdio::piped())
            .args(["display-message", "-p", "-t", name, "#{pane_pid}"])
            .output()
            .unwrap();
        assert!(output.status.success());
        std::str::from_utf8(&output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn start_cat(fixture: &Fixture, name: &str) -> i32 {
        assert!(
            fixture
                .command()
                .args([
                    "new-session",
                    "-d",
                    "-x",
                    "120",
                    "-y",
                    "20",
                    "-s",
                    name,
                    "cat"
                ])
                .status()
                .unwrap()
                .success()
        );
        pane_pid(fixture, name)
    }

    #[tokio::test]
    async fn registered_composer_refuses_a_stale_cursor_before_input() {
        use crate::tmux_observation::{PaneCaptures, registered_live_pane};

        if !crate::tmux_observation::available().await {
            return;
        }
        let fixture = Fixture::new();
        let name = "reverie-abcd";
        let socket = &fixture.0;
        let pid = start_cat(&fixture, name);
        let pane = registered_live_pane(socket, name, pid).await.unwrap();
        let current = PaneCaptures::default()
            .composer_screen(socket, &pane)
            .await
            .unwrap()
            .geometry
            .unwrap();
        let stale = PaneGeometry {
            cursor_x: (current.cursor_x + 1) % current.cols,
            ..current
        };
        let refused =
            start_registered_at_composer(socket, &pane, &stale, Input::Literal("refused".into()))
                .unwrap()
                .outcome()
                .await;
        assert_eq!(refused, InputOutcome::Refused);
        assert!(
            start_registered_at_composer(socket, &pane, &current, Input::Literal("current".into()))
                .unwrap()
                .confirmed()
                .await
        );
        let screen = capture_text(socket, name, None, false).await.unwrap();
        assert!(!screen.contains("refused"));
    }

    #[tokio::test]
    async fn private_tmux_receives_literal_text_separate_enter_and_bracketed_paste() {
        if !crate::tmux_observation::available().await {
            return;
        }
        let fixture = Fixture::new();
        let name = "reverie-abcd";
        let socket = &fixture.0;
        let pid = start_cat(&fixture, name);
        let keys = "-café 界 $HOME # 'quoted' \\ end;";
        let buffer = || BufferName::parse("reverie-0123456789ab".into()).unwrap();
        assert!(
            start(socket, name, pid, Input::Literal(keys.into()))
                .unwrap()
                .confirmed()
                .await
        );
        assert!(
            start(socket, name, pid, Input::Enter)
                .unwrap()
                .confirmed()
                .await
        );
        timeout_at(
            Instant::now() + std::time::Duration::from_secs(5),
            wait_for_lines(socket, name, &[(keys, 2)]),
        )
        .await
        .expect("cat should have received and echoed the submitted line");
        assert!(
            start(
                socket,
                name,
                pid,
                Input::Stage(buffer(), "pasted text | ;".into())
            )
            .unwrap()
            .confirmed()
            .await
        );
        assert!(
            !capture_text(socket, name, None, false)
                .await
                .unwrap()
                .contains("pasted text")
        );
        assert!(
            start(socket, name, pid, Input::Paste(buffer()))
                .unwrap()
                .confirmed()
                .await
        );
        timeout_at(
            Instant::now() + std::time::Duration::from_secs(3),
            wait_for_lines(socket, name, &[(keys, 2), ("pasted text | ;", 1)]),
        )
        .await
        .expect("typed text and pasted bytes should be visible on separate lines");
        assert!(
            start(
                socket,
                name,
                pid,
                Input::Stage(buffer(), "unissued fixture".into())
            )
            .unwrap()
            .confirmed()
            .await
        );
        assert!(
            start(socket, name, pid, Input::Discard(buffer()))
                .unwrap()
                .confirmed()
                .await
        );
        assert!(
            !capture_text(socket, name, None, false)
                .await
                .unwrap()
                .contains("unissued fixture")
        );
    }

    #[tokio::test]
    async fn a_replaced_pane_refuses_each_visible_effect_from_the_original_pid() {
        if !crate::tmux_observation::available().await {
            return;
        }
        let fixture = Fixture::new();
        let socket = &fixture.0;
        let name = "reverie-abcd";
        let pid = start_cat(&fixture, name);
        let buffer = || BufferName::parse("reverie-76543210abcd".into()).unwrap();
        let text = "original pane text";
        assert!(
            start(socket, name, pid, Input::Stage(buffer(), text.into()))
                .unwrap()
                .confirmed()
                .await
        );
        assert!(
            fixture
                .command()
                .args(["respawn-pane", "-k", "-t", name, "cat"])
                .status()
                .unwrap()
                .success()
        );
        for input in [
            Input::Literal(text.into()),
            Input::Enter,
            Input::Escape,
            Input::Paste(buffer()),
        ] {
            assert_eq!(
                start(socket, name, pid, input).unwrap().outcome().await,
                InputOutcome::Refused
            );
        }
        assert!(
            !capture_text(socket, name, None, false)
                .await
                .unwrap()
                .contains(text)
        );
        let current = pane_pid(&fixture, name);
        assert_ne!(current, pid);
        let missing = BufferName::parse("reverie-abcd76543210".into()).unwrap();
        assert_eq!(
            start(socket, name, current, Input::Paste(missing))
                .unwrap()
                .outcome()
                .await,
            InputOutcome::Unconfirmed
        );
        assert!(
            start(socket, name, current, Input::Paste(buffer()))
                .unwrap()
                .confirmed()
                .await
        );
        timeout_at(
            Instant::now() + std::time::Duration::from_secs(3),
            wait_for_lines(socket, name, &[(text, 1)]),
        )
        .await
        .unwrap();
    }
}
