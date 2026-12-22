//! What a session's run mode and pane say about it, apart from any store, tmux or HTTP.
use crate::{
    session_terminal::{PanePlacement, RuntimeHealth, SessionTerminal},
    terminal_pane::PaneExit,
};

/// How room messages reach a session's agent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChatDelivery {
    /// Typed into the pane's composer.
    Typed,
    /// Read by the agent through the chat API.
    Polled,
    /// A shell or an unregistered mode: room text would run as commands.
    None,
}

/// The parts of an owner-registered CLI that decide chat delivery.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CustomCli {
    pub agent: bool,
    pub polls: bool,
    pub accepts_chat: bool,
}

impl ChatDelivery {
    /// A shipped CLI's delivery is part of the release and no registry file changes it. Any
    /// other mode needs an explicit registration. The console drops a polling registration that
    /// is not an agent or that also takes typed chat, so such a mode takes no chat.
    pub fn of(mode: &str, custom: Option<CustomCli>) -> Self {
        match mode {
            "claude" | "opencode" | "codex" | "gemini" | "antigravity" | "pi" | "grok"
            | "deepseek" | "omp" => Self::Typed,
            "hands" => Self::Polled,
            "shell" => Self::None,
            _ => custom.map_or(Self::None, |cli| match (cli.polls, cli.accepts_chat) {
                (true, false) if cli.agent => Self::Polled,
                (false, true) => Self::Typed,
                _ => Self::None,
            }),
        }
    }

    pub fn accepts_chat(self) -> bool {
        self == Self::Typed
    }

    pub fn polls_chat(self) -> bool {
        self == Self::Polled
    }
}

/// Where a session runs and which viewer fence it saved.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Placement {
    pub docker: bool,
    pub docker_continuation: bool,
    pub remote: bool,
    /// The Office reaches its panes through a worker socket.
    pub worker_socket: bool,
    pub discovered: bool,
    pub viewer_hold: bool,
}

/// The pane and viewer state of a listed session, as the Office reports it after a restart
/// and one reading of the pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneView {
    pub exit: Option<PaneExit>,
    pub health: &'static str,
    pub health_scope: &'static str,
    pub viewer_input_held: bool,
    pub viewer_inspection_requested: bool,
    pub viewer_health: &'static str,
}

impl PaneView {
    /// `exit` is a first-hand reading of a dead pane. It counts only for a pane whose
    /// provenance lets it attest to its agent.
    pub fn observe(saved: Placement, pid: Option<i32>, exit: Option<PaneExit>) -> Self {
        let placement = PanePlacement::select(saved.docker, saved.remote, saved.worker_socket);
        let mut terminal = SessionTerminal::new(
            placement,
            saved.discovered,
            saved.docker_continuation,
            saved.viewer_hold,
        );
        terminal.record_exit(true, exit);
        let health = terminal.health();
        let terminal_scope = terminal.transport_scope();
        let exit = terminal.exit();
        let held = terminal.input_held();
        let disconnected = held
            || (terminal_scope
                && (health == RuntimeHealth::Disconnected || exit.is_some() || pid.is_none()));
        let viewer_health = if disconnected {
            "disconnected"
        } else if pid.is_some_and(|pid| pid > 0) && exit.is_none() {
            "connected"
        } else {
            "unknown"
        };
        Self {
            exit,
            health: match health {
                RuntimeHealth::Unknown => "unknown",
                RuntimeHealth::Dead => "dead",
                RuntimeHealth::Disconnected => "disconnected",
            },
            health_scope: if terminal_scope {
                "terminal"
            } else {
                "provider"
            },
            viewer_input_held: held,
            viewer_inspection_requested: terminal.inspection_requested(),
            viewer_health,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_modes_keep_their_delivery_whatever_a_registry_file_says() {
        let custom = Some(CustomCli {
            agent: true,
            polls: true,
            accepts_chat: false,
        });
        for mode in [
            "claude",
            "opencode",
            "codex",
            "gemini",
            "antigravity",
            "pi",
            "grok",
            "deepseek",
            "omp",
        ] {
            assert_eq!(
                ChatDelivery::of(mode, custom),
                ChatDelivery::Typed,
                "{mode}"
            );
        }
        assert_eq!(ChatDelivery::of("hands", None), ChatDelivery::Polled);
        let typed = Some(CustomCli {
            agent: true,
            polls: false,
            accepts_chat: true,
        });
        assert_eq!(ChatDelivery::of("shell", typed), ChatDelivery::None);
        assert!(!ChatDelivery::of("shell", typed).accepts_chat());
    }

    #[test]
    fn a_custom_mode_needs_an_explicit_registration() {
        assert_eq!(ChatDelivery::of("local", None), ChatDelivery::None);
        let cli = |agent, polls, accepts_chat| {
            Some(CustomCli {
                agent,
                polls,
                accepts_chat,
            })
        };
        assert_eq!(
            ChatDelivery::of("local", cli(true, false, false)),
            ChatDelivery::None
        );
        assert_eq!(
            ChatDelivery::of("local", cli(true, false, true)),
            ChatDelivery::Typed
        );
        assert_eq!(
            ChatDelivery::of("local", cli(true, true, false)),
            ChatDelivery::Polled
        );
        assert_eq!(
            ChatDelivery::of("local", cli(true, true, true)),
            ChatDelivery::None
        );
        assert_eq!(
            ChatDelivery::of("local", cli(false, true, false)),
            ChatDelivery::None
        );
        assert!(ChatDelivery::of("local", cli(true, true, false)).polls_chat());
    }

    #[test]
    fn a_local_pane_attests_to_its_agent_and_a_transported_one_to_its_viewer() {
        let exit = Some(PaneExit {
            status: Some(1.0),
            signal: None,
            at: 5.0,
        });
        let local = PaneView::observe(Placement::default(), Some(7), None);
        assert_eq!(
            (local.health, local.health_scope, local.viewer_health),
            ("unknown", "provider", "connected")
        );
        let exited = PaneView::observe(Placement::default(), Some(7), exit);
        assert_eq!(exited.exit, exit);
        assert_eq!((exited.health, exited.viewer_health), ("dead", "unknown"));

        let docker = Placement {
            docker: true,
            docker_continuation: true,
            ..Placement::default()
        };
        let boxed = PaneView::observe(docker, Some(7), exit);
        assert_eq!(boxed.exit, None, "a viewer pane says nothing of its agent");
        assert_eq!(
            (boxed.health, boxed.health_scope, boxed.viewer_health),
            ("unknown", "terminal", "connected")
        );
        let held = PaneView::observe(
            Placement {
                viewer_hold: true,
                ..docker
            },
            Some(7),
            None,
        );
        assert!(held.viewer_input_held && !held.viewer_inspection_requested);
        assert_eq!(held.viewer_health, "disconnected");
        let local_hold = Placement {
            viewer_hold: true,
            ..Placement::default()
        };
        assert!(!PaneView::observe(local_hold, Some(7), None).viewer_input_held);
        let discovered = Placement {
            discovered: true,
            ..Placement::default()
        };
        assert_eq!(PaneView::observe(discovered, Some(7), exit).exit, None);
    }
}
