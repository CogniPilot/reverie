//! Construct a terminal and its provider authority from one live session.
use reverie_core::{
    live_sessions::{SessionIdentity, SessionSubject},
    provider_hooks::Authority,
    provider_launch::LaunchPlacement,
    session_terminal::{PanePlacement, PaneRouting, SessionTerminal, runtime::Runtime},
};
use std::{cell::RefCell, rc::Rc};

pub struct SessionConfiguration {
    pub use_mux: bool,
    pub docker: bool,
    pub remote: bool,
    pub worker_socket: Option<String>,
    pub resource_launch: bool,
    pub remote_viewer: bool,
    pub discovered: bool,
    pub docker_continuation: bool,
    pub restored_hold: bool,
    pub restored_unconfirmed_input: bool,
}

pub struct SessionControls {
    pub subject: SessionSubject,
    pub terminal: SessionTerminal,
    pub hooks: Authority,
    pub launch: LaunchPlacement,
}

impl SessionControls {
    pub fn bind(
        config: SessionConfiguration,
        source: Rc<SessionIdentity>,
        runtime: Rc<RefCell<Runtime>>,
    ) -> Self {
        let placement = PanePlacement::select(
            config.docker,
            config.remote,
            config
                .worker_socket
                .as_ref()
                .is_some_and(|socket| !socket.is_empty()),
        );
        let routing = if config.use_mux {
            PaneRouting::Mux
        } else {
            PaneRouting::Direct
        };
        let mut terminal = SessionTerminal::with_routing(
            placement,
            config.discovered,
            config.docker_continuation,
            config.restored_hold,
            routing,
        );
        if config.restored_unconfirmed_input {
            terminal.hold_unconfirmed_input();
        }
        let launch = LaunchPlacement::new(
            placement,
            config.worker_socket,
            source.origin().worker_attach_only || config.remote_viewer,
            config.resource_launch,
            config.docker_continuation,
        );
        let (subject, hooks) = SessionSubject::with_provider(source, runtime, &terminal);
        Self {
            subject,
            terminal,
            hooks,
            launch,
        }
    }
}
