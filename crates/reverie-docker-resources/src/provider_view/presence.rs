use super::{REFUSED, Result, Scope, custody, pane_id, processes};
use reverie_contracts::boxed_provider::EXIT_LINES;
use serde_json::json;

pub(super) fn observe(scope: &Scope) -> Result<String> {
    let Some(socket) = custody::checked_socket(&scope.socket)? else {
        return absent_if_no_tmux();
    };
    let list = scope.query(&["list-sessions", "-F", "#{session_name}"], 4096)?;
    if list.status.code() == Some(1)
        && list.stdout.is_empty()
        && list.stderr == format!("no server running on {}\n", socket.display())
    {
        return Ok("ABSENT".to_owned());
    }
    if !list.status.success() {
        return Err(REFUSED);
    }
    let target = scope.target.strip_prefix('=').ok_or(REFUSED)?;
    match list.stdout.lines().filter(|line| *line == target).count() {
        0 => Ok("ABSENT".to_owned()),
        1 => match ended(scope)? {
            Some(exit) => retained_exit(scope, exit),
            None => Ok(scope.live_pane()?.json().to_string()),
        },
        _ => Err(REFUSED),
    }
}

fn absent_if_no_tmux() -> Result<String> {
    if processes::tmux_may_run()? {
        return Err(REFUSED);
    }
    Ok("ABSENT".to_owned())
}

#[derive(PartialEq, Eq)]
struct Ended {
    pane: String,
    status: Option<u8>,
    signal: Option<u8>,
}

fn ended(scope: &Scope) -> Result<Option<Ended>> {
    decode_end(
        &scope.read_target("#{pane_dead}|#{pane_id}|#{pane_dead_status}|#{pane_dead_signal}")?,
    )
}

fn decode_end(text: &str) -> Result<Option<Ended>> {
    let text = text.strip_suffix('\n').ok_or(REFUSED)?;
    if text.starts_with("0|") {
        return Ok(None);
    }
    let mut fields = text.split('|');
    if fields.next() != Some("1") {
        return Err(REFUSED);
    }
    let pane = pane_id(fields.next().ok_or(REFUSED)?)?;
    let status = number(fields.next().ok_or(REFUSED)?, 0, 255)?;
    let signal = number(fields.next().ok_or(REFUSED)?, 1, 128)?;
    if fields.next().is_some() || (status.is_none() && signal.is_none()) {
        return Err(REFUSED);
    }
    Ok(Some(Ended {
        pane,
        status,
        signal,
    }))
}

fn number(field: &str, min: u8, max: u8) -> Result<Option<u8>> {
    if field.is_empty() {
        return Ok(None);
    }
    if field.len() > 3 || !field.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(REFUSED);
    }
    let number = field.parse::<u8>().map_err(|_| REFUSED)?;
    if !(min..=max).contains(&number) {
        return Err(REFUSED);
    }
    Ok(Some(number))
}

fn retained_exit(scope: &Scope, exit: Ended) -> Result<String> {
    scope.verify_binding()?;
    let screen = scope.query(
        &["capture-pane", "-p", "-J", "-S", "-200", "-t", &exit.pane],
        262144,
    )?;
    if !screen.status.success() || ended(scope)?.as_ref() != Some(&exit) {
        return Err(REFUSED);
    }
    scope.verify_binding()?;
    let mut lines: Vec<_> = screen
        .stdout
        .lines()
        .rev()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .take(EXIT_LINES)
        .map(|line| String::from_utf16_lossy(&line.encode_utf16().take(1024).collect::<Vec<_>>()))
        .collect();
    lines.reverse();
    Ok(format!(
        "EXITED {}",
        json!({"status": exit.status, "signal": exit.signal, "lines": lines})
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_pane_report_requires_an_exact_dead_pane_and_exit_reason() {
        let ended = decode_end("1|%42||9\n").unwrap().unwrap();
        assert_eq!(ended.pane, "%42");
        assert_eq!(ended.signal, Some(9));
        assert!(decode_end("0|%42||\n").unwrap().is_none());
        for invalid in ["1|%42||\n", "1|!42|1|\n", "1|%42|260|\n", "1|%42||0\n"] {
            assert!(decode_end(invalid).is_err());
        }
    }
}
