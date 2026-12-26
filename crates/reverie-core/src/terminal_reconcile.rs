//! Reconcile the saved Office session registry with one tmux pane report.
use crate::terminal_pane::PaneRow;
use std::collections::{HashMap, HashSet};

pub struct TrackedSession<'a> {
    pub id: &'a str,
    pub mux_name: &'a str,
}

pub struct ObservedSession<'a> {
    pub id: &'a str,
    pub pid: Option<i32>,
}

pub struct DiscoveredSession<'a> {
    pub id: String,
    pub mux_name: &'a str,
    pub pid: i32,
}

pub struct Reconciliation<'a> {
    pub tracked: Vec<ObservedSession<'a>>,
    pub discovered: Vec<DiscoveredSession<'a>>,
    pub unsafe_names: Vec<&'a str>,
}

const LOCAL_MUX_PREFIX: &str = "reverie-";

pub fn local_name_fragment(name: &str) -> Option<&str> {
    let fragment = name.strip_prefix(LOCAL_MUX_PREFIX)?;
    (!fragment.is_empty()
        && fragment
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'f' | b'0'..=b'9' | b'-')))
    .then_some(fragment)
}

pub fn reconcile<'a>(sessions: &[TrackedSession<'a>], rows: &'a [PaneRow]) -> Reconciliation<'a> {
    // Multiple panes can share a session. Keep the last reported PID and the
    // first occurrence's position, matching the registry's prior ordering.
    let mut active: HashMap<_, _> = rows
        .iter()
        .filter_map(|pane| Some((pane.session_name.as_str(), pane.pid?)))
        .collect();
    let mut result = Reconciliation {
        tracked: sessions
            .iter()
            .map(|session| ObservedSession {
                id: session.id,
                pid: active.get(session.mux_name).copied(),
            })
            .collect(),
        discovered: Vec::new(),
        unsafe_names: Vec::new(),
    };
    for session in sessions {
        active.remove(session.mux_name);
    }
    let session_ids: HashSet<_> = sessions.iter().map(|session| session.id).collect();
    for row in rows {
        if row.pid.is_some()
            && let Some(pid) = active.remove(row.session_name.as_str())
        {
            result.discover(&row.session_name, pid, &session_ids);
        }
    }
    result
}

impl<'a> Reconciliation<'a> {
    fn discover(&mut self, name: &'a str, pid: i32, reserved_ids: &HashSet<&str>) {
        let Some(fragment) = local_name_fragment(name) else {
            if name.starts_with(LOCAL_MUX_PREFIX) {
                self.unsafe_names.push(name);
            }
            return;
        };
        let id = format!("restored-{fragment}");
        if !reserved_ids.contains(id.as_str()) {
            self.discovered.push(DiscoveredSession {
                id,
                mux_name: name,
                pid,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, pid: i32) -> PaneRow {
        PaneRow {
            session_name: name.into(),
            pid: Some(pid),
            dead: None,
            exit_status: None,
            exit_signal: None,
        }
    }

    #[test]
    fn keeps_tracked_order_and_does_not_adopt_remote_or_malformed_names() {
        let tracked = [
            TrackedSession {
                id: "existing",
                mux_name: "reverie-a",
            },
            TrackedSession {
                id: "absent",
                mux_name: "reverie-b",
            },
            TrackedSession {
                id: "also-existing",
                mux_name: "reverie-a",
            },
        ];
        let rows = [
            row("reverie-c", 20),
            row("reverie-ssh-f", 21),
            row("reverie-a", 22),
            row("reverie-dkr-f", 23),
            row("different-socket", 24),
            row("reverie-d", 25),
            row("reverie-c", 26),
            row("reverie-a", 27),
        ];
        let plan = reconcile(&tracked, &rows);
        let tracked = plan
            .tracked
            .iter()
            .map(|row| (row.id, row.pid))
            .collect::<Vec<_>>();
        assert_eq!(
            tracked,
            [
                ("existing", Some(27)),
                ("absent", None),
                ("also-existing", Some(27))
            ]
        );
        let discovered = plan
            .discovered
            .iter()
            .map(|row| (row.id.as_str(), row.pid))
            .collect::<Vec<_>>();
        assert_eq!(discovered, [("restored-c", 26), ("restored-d", 25)]);
        assert_eq!(plan.unsafe_names, ["reverie-ssh-f", "reverie-dkr-f"]);
    }

    #[test]
    fn discovery_cannot_replace_an_existing_session_with_the_same_synthetic_id() {
        let tracked = [TrackedSession {
            id: "restored-c",
            mux_name: "reverie-a",
        }];
        let rows = [row("reverie-a", 20), row("reverie-c", 21)];
        let plan = reconcile(&tracked, &rows);
        assert_eq!(plan.tracked[0].pid, Some(20));
        assert!(plan.discovered.is_empty());
    }
}
