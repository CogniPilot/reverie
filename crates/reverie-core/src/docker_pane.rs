//! A name can select an unrelated tmux session, even by prefix. The Office
//! gives each container launch an independent key and records the inner
//! pane identity at creation. Only that installation can match a late stop.

const VARIABLE: &str = "REVERIE_DOCKER_PANE_KEY";
const MARKER: &str = "@reverie_docker_pane";
const PANE: &str = "#{session_name}:#{session_id}:#{pane_id}:#{pane_pid}";
pub const RECOVERY: &str = "@reverie-provider-recovery";
pub const RECOVERY_START: &str = "@reverie-provider-recovery-start";
const LAUNCH_WINDOW: u32 = 120;
const EVIDENCE_SECONDS: u32 = 900;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DockerPane {
    target: String,
    key: String,
    employee: bool,
}

impl DockerPane {
    /// Legacy placements use eight characters, employee placements the full id.
    /// Both are restricted to literal components of a tmux target.
    pub fn checked(id: &str, employee: bool, key: &str) -> Option<Self> {
        if key.len() != 32
            || !key.bytes().all(|c| c.is_ascii_hexdigit())
            || id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            || employee && !crate::ids::canonical(id)
        {
            return None;
        }
        let suffix = if employee { id } else { &id[..id.len().min(8)] };
        Some(Self {
            target: format!("reverie-dkr-{suffix}"),
            key: key.to_owned(),
            employee,
        })
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    /// A session environment selection belongs to new-session, never to the
    /// server's global environment or to an existing session on reattach.
    pub fn environment(&self) -> String {
        format!("{VARIABLE}={}", self.key)
    }

    /// Do not replace an earlier receipt on an attach or a respawn.
    pub fn record(&self) -> Vec<String> {
        vec![
            "set-option".into(),
            "-poqF".into(),
            "-t".into(),
            format!("={}:", self.target),
            MARKER.into(),
            format!("#{{{VARIABLE}}}:{PANE}"),
        ]
    }

    fn matches(key: &str) -> String {
        let identity = format!("#{{==:#{{{MARKER}}},{key}:{PANE}}}");
        let single = "#{&&:#{==:#{session_windows},1},#{&&:#{==:#{window_panes},1},#{==:#{window_linked},0}}}";
        let free = format!("#{{&&:#{{==:#{{{RECOVERY}}},}},#{{==:#{{{RECOVERY_START}}},}}}}");
        format!("#{{&&:{identity},#{{&&:{single},{free}}}}}")
    }

    fn close(&self) -> String {
        format!("kill-session -t ={}", self.target)
    }

    fn if_dead() -> String {
        let key = format!("#{{{VARIABLE}}}");
        let owned = Self::matches(&key);
        let predicate = format!("#{{&&:#{{pane_dead}},#{{&&:{key},{owned}}}}}");
        // run-shell -C expands a format before it waits. Take the original
        // pane number and PID now. Escape every observation for the later
        // if-shell so the timer cannot reuse the old answer.
        let original = "##{==:##{pane_id}:##{pane_pid},#{pane_id}:#{pane_pid}}";
        let predicate = format!("##{{&&:{original},{}}}", predicate.replace('#', "##"));
        // Only tmux's numeric pane reference enters the queued command.
        // All sessions on this server must inherit the same hook.
        format!(r##"if-shell -F -t #{{pane_id}} "{predicate}" "kill-session -t #{{pane_id}}""##)
    }

    /// Set up evidence retention before an employee's new provider can exit.
    /// Ordinary case servers are shared and never receive global hooks.
    pub fn exit_evidence(&self) -> Vec<Vec<String>> {
        if !self.employee {
            return Vec::new();
        }
        let early =
            format!("#{{e|<:#{{e|-:#{{pane_dead_time}},#{{session_created}}}},{LAUNCH_WINDOW}}}");
        let close = Self::if_dead();
        // A foreground delay would stall the server's other pane-died
        // handlers for the full evidence period.
        let hook = format!(
            r#"if-shell -F "{early}" {{ run-shell -b -d {EVIDENCE_SECONDS} -C '{close}' }} {{ run-shell -C '{close}' }}"#
        );
        vec![
            vec![
                "set-option".into(),
                "-g".into(),
                "remain-on-exit".into(),
                "failed".into(),
            ],
            vec!["set-hook".into(), "-g".into(), "pane-died".into(), hook],
        ]
    }

    /// Resolve and check inside the same tmux invocation. A missing literal
    /// target must not select a session whose name merely starts the same way.
    pub fn stop(&self) -> Vec<String> {
        vec![
            "if-shell".into(),
            "-F".into(),
            "-t".into(),
            format!("={}:", self.target),
            Self::matches(&self.key),
            self.close(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_or_ambiguous_target_components() {
        let key = "1".repeat(32);
        for id in [
            "",
            "topic:1",
            "space name",
            "*,",
            "bad.id",
            "missing/target",
        ] {
            assert!(DockerPane::checked(id, false, &key).is_none());
        }
        let id = "00112233-4455-4677-8899-aabbccddeeff";
        assert!(DockerPane::checked(id, true, "old").is_none());
        assert!(DockerPane::checked(&id[..35], true, &key).is_none());
        let legacy = DockerPane::checked(id, false, &key).unwrap();
        assert_eq!(legacy.target(), "reverie-dkr-00112233");
        let employee = DockerPane::checked(id, true, &key).unwrap();
        assert_eq!(employee.target(), format!("reverie-dkr-{id}"));
        assert!(!employee.record().join(" ").contains(&key));
        assert!(employee.stop().join(" ").contains(&key));
    }
}
