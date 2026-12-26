//! The batched pane report supplied by tmux.
pub use reverie_core::terminal_pane::Liveness;
use reverie_core::terminal_pane::PaneRow;

// tmux emits the delimiter verbatim even in contexts where a tab escape would
// be printed literally. A short report from older tmux can still supply a pid.
pub const FORMAT: &str =
    "#{session_name}|#{pane_pid}|#{pane_dead}|#{pane_dead_status}|#{pane_dead_signal}";

// Keep the session name last. Spaces in a name are part of the exact match.
pub const LIVENESS_FORMAT: &str = "#{pane_dead} #{pane_pid} #{session_name}";

pub const GEOMETRY_FORMAT: &str =
    "#{cursor_x} #{cursor_y} #{pane_width} #{pane_height} #{history_size} #{alternate_on}";

#[derive(Debug, PartialEq, Eq)]
pub struct PaneGeometry {
    pub cols: u32,
    pub rows: u32,
    pub cursor_x: u32,
    pub cursor_y: u32,
    pub history_lines: Option<u32>,
    pub alternate_on: Option<bool>,
}

/// Scrollback depth and screen mode are optional observations independent of the caret.
pub fn geometry(header: &str) -> Option<PaneGeometry> {
    let mut fields = header.split_ascii_whitespace();
    let cursor_x = fields.next()?.parse().ok()?;
    let cursor_y = fields.next()?.parse().ok()?;
    let cols = fields.next()?.parse().ok().filter(|cols| *cols > 0)?;
    let rows = fields.next()?.parse().ok().filter(|rows| *rows > 0)?;
    let history_lines = fields.next().and_then(|raw| raw.parse().ok());
    let alternate_on = match fields.next() {
        Some("0") => Some(false),
        Some("1") => Some(true),
        _ => None,
    };
    Some(PaneGeometry {
        cols,
        rows,
        cursor_x,
        cursor_y,
        history_lines,
        alternate_on,
    })
}

pub fn liveness(output: Option<&str>, session: &str) -> Liveness {
    read_liveness(output, session, None)
}

/// Registered reads accept a live or dead row only for the original pane PID.
pub fn registered_liveness(output: Option<&str>, session: &str, pid: i32) -> Liveness {
    read_liveness(output, session, Some(pid))
}

fn read_liveness(output: Option<&str>, session: &str, expected_pid: Option<i32>) -> Liveness {
    let Some(output) = output else {
        return Liveness::Unreadable;
    };
    let mut matching = output.split('\n').filter_map(|row| {
        let (dead, rest) = row.split_once(' ')?;
        let (pid, name) = rest.split_once(' ')?;
        (name == session).then_some((dead, pid))
    });
    let Some((dead, pid)) = matching.next() else {
        return Liveness::Missing;
    };
    if matching.next().is_some() {
        return Liveness::Ambiguous;
    }
    let pid = live_pid(pid);
    if expected_pid.is_some() && pid != expected_pid {
        return Liveness::Unreadable;
    }
    match dead {
        "1" => Liveness::Dead,
        "0" => pid.map_or(Liveness::Unreadable, Liveness::Live),
        _ => Liveness::Unreadable,
    }
}

/// Every live pane row of a liveness report, as its session name and process id. A session
/// with several panes yields one item for each, so a caller that already knows which process
/// it registered can confirm that exact pair where [`liveness`] would answer `Ambiguous`.
pub fn live_panes(output: &str) -> impl Iterator<Item = (&str, i32)> {
    output.split('\n').filter_map(|row| {
        let (dead, rest) = row.split_once(' ')?;
        let (pid, name) = rest.split_once(' ')?;
        (dead == "0").then_some(name).zip(live_pid(pid))
    })
}

fn live_pid(raw: &str) -> Option<i32> {
    if !matches!(raw.as_bytes().first(), Some(b'1'..=b'9')) {
        return None;
    }
    raw.parse().ok()
}

pub fn parse(output: &str) -> Vec<PaneRow> {
    output.split('\n').filter_map(parse_row).collect()
}

/// Reconciliation can remove a saved session only after every pane row was readable.
pub fn reconciliation_rows(output: &str) -> Option<Vec<PaneRow>> {
    output
        .lines()
        .map(|line| parse_row(line).filter(|row| row.pid.is_some()))
        .collect()
}

fn parse_row(line: &str) -> Option<PaneRow> {
    let mut fields = line.split('|');
    let name = fields.next().filter(|name| !name.is_empty())?;
    let pid = live_pid(fields.next()?);
    let dead = match fields.next() {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    };
    let status = fields.next();
    let signal = fields.next();
    let exit_signal = number(signal);
    // A malformed nonempty signal is ambiguous. Even an explicit zero status
    // then provides insufficient evidence of a clean exit.
    let exit_status = if signal.is_some_and(|raw| !raw.is_empty()) && exit_signal.is_none() {
        None
    } else {
        number(status)
    };
    Some(PaneRow {
        session_name: name.to_owned(),
        pid,
        dead,
        exit_status,
        exit_signal,
    })
}

fn number(field: Option<&str>) -> Option<f64> {
    Some(f64::from(field?.parse::<i32>().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_preserves_the_caret_when_optional_observations_are_unavailable() {
        let expected = PaneGeometry {
            cols: 120,
            rows: 40,
            cursor_x: 3,
            cursor_y: 5,
            history_lines: None,
            alternate_on: None,
        };
        for raw in [
            "3 5 120 40",
            "3 5 120 40 ",
            "3 5 120 40 x 2",
            "3 5 120 40 -1 x",
        ] {
            assert_eq!(geometry(raw).as_ref(), Some(&expected));
        }
        assert!(geometry("x 5 120 40 812").is_none());
        assert!(geometry("3 5 0 40 812").is_none());
        assert_eq!(geometry("3 5 120 40 0 1\n").unwrap().history_lines, Some(0));
        assert_eq!(
            geometry("3 5 120 40 29 1\n").unwrap().alternate_on,
            Some(true)
        );
        assert_eq!(
            geometry("3 5 120 40 29 0").unwrap().alternate_on,
            Some(false)
        );
    }

    #[test]
    fn incomplete_reports_cannot_prove_a_session_missing() {
        assert!(reconciliation_rows("").unwrap().is_empty());
        assert_eq!(
            reconciliation_rows("reverie-ab|45|0|||\n").unwrap().len(),
            1
        );
        assert!(reconciliation_rows("reverie-ab|45|0|||\nreverie-ac|oops|\n").is_none());
        assert!(reconciliation_rows("unparseable tmux report").is_none());
    }

    #[test]
    fn malformed_exit_fields_cannot_be_read_as_a_clean_exit() {
        let rows = parse("rev|123|1|0junk|\nrev|123|1|0|?\nrev|123|1|0|");
        assert_eq!(rows[0].exit_status, None);
        assert_eq!(rows[1].exit_status, None);
        assert_eq!(rows[2].exit_status, Some(0.0));
    }

    #[test]
    fn exact_liveness_requires_a_single_pane_and_a_bounded_pid() {
        assert_eq!(
            liveness(Some("0 24 rev\n0 42 rev with spaces"), "rev with spaces"),
            Liveness::Live(42)
        );
        assert_eq!(
            liveness(Some("0 24 rev\n? missing rev"), "rev"),
            Liveness::Ambiguous
        );
        assert_eq!(
            liveness(Some("0 2147483648 rev"), "rev"),
            Liveness::Unreadable
        );
    }

    #[test]
    fn live_panes_lists_each_running_pane_of_a_shared_session() {
        let report = "0 24 rev\n1 25 rev\n0 26 rev\n0 0 idle\n? 27 rev\n0 28 rev with spaces\n";
        assert_eq!(
            live_panes(report).collect::<Vec<_>>(),
            [("rev", 24), ("rev", 26), ("rev with spaces", 28)]
        );
    }
}
