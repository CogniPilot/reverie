//! The original terminal selects its provider path. A later change of the
//! worker endpoint cannot turn a local launch into a worker launch or back.
use crate::session_terminal::PanePlacement;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transport {
    LocalPty,
    LocalMux,
    NativeOrdinary,
    ProtectedResource,
    Remote,
    Docker,
}

impl Transport {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "local-pty" => Self::LocalPty,
            "local-mux" => Self::LocalMux,
            "native-ordinary" => Self::NativeOrdinary,
            "protected-resource" => Self::ProtectedResource,
            "remote" => Self::Remote,
            "docker" => Self::Docker,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LocalPty => "local-pty",
            Self::LocalMux => "local-mux",
            Self::NativeOrdinary => "native-ordinary",
            Self::ProtectedResource => "protected-resource",
            Self::Remote => "remote",
            Self::Docker => "docker",
        }
    }

    pub fn local(self) -> bool {
        matches!(self, Self::LocalPty | Self::LocalMux)
    }
}

pub struct LaunchPlacement {
    pane: PanePlacement,
    viewer: bool,
    resource: bool,
    continuation: bool,
    socket: Option<String>,
}

enum Role {
    Viewer,
    Ordinary,
    Continuation,
    Resource,
}

#[derive(Clone, Copy)]
enum LaunchRequest {
    Prompt,
    Start {
        multiplexed: bool,
        docker_launch: bool,
    },
}

/// Dispatch evidence is derived from this one route. In particular, a viewer
/// has neither a publication transport nor a new hook generation.
#[derive(Debug, Eq, PartialEq)]
pub enum LaunchPath {
    Viewer,
    LocalPty,
    LocalMux,
    WorkerPane(String),
    WorkerPrompt(String),
    Resource(Option<String>),
    Remote,
    Docker,
    Continuation,
}

impl LaunchPlacement {
    pub fn new(
        pane: PanePlacement,
        socket: Option<String>,
        viewer: bool,
        resource: bool,
        continuation: bool,
    ) -> Self {
        Self {
            pane,
            viewer,
            resource,
            continuation,
            socket: socket.filter(|s| !s.is_empty()),
        }
    }

    // A viewer can still require its original transport. Keep those restrictions
    // even when viewing takes precedence over dispatch in the role selection.
    pub fn resource_replacement(&self) -> bool {
        self.resource
    }

    pub fn boxed_continuation(&self) -> bool {
        self.continuation
    }

    fn role(&self) -> Role {
        if self.viewer {
            Role::Viewer
        } else if self.resource {
            Role::Resource
        } else if self.continuation {
            Role::Continuation
        } else {
            Role::Ordinary
        }
    }

    pub fn select_prompt(&self, socket: Option<&str>) -> Option<LaunchPath> {
        self.select(LaunchRequest::Prompt, socket)
    }

    pub fn select_start(
        &self,
        authority: &crate::provider_hooks::Authority,
        terminal: &crate::session_terminal::SessionTerminal,
        docker_launch: bool,
        socket: Option<&str>,
    ) -> Option<LaunchPath> {
        if !authority.owns_terminal(terminal) {
            return None;
        }
        self.select(
            LaunchRequest::Start {
                multiplexed: terminal.uses_mux(),
                docker_launch,
            },
            socket,
        )
    }

    pub fn bind_boxed_viewer(
        &self,
        authority: &crate::provider_hooks::Authority,
        terminal: &mut crate::session_terminal::SessionTerminal,
    ) -> bool {
        self.boxed_continuation()
            && authority.owns_terminal(terminal)
            && terminal.bind_boxed_viewer()
    }

    fn select(&self, request: LaunchRequest, socket: Option<&str>) -> Option<LaunchPath> {
        let (mux, docker_launch) = match request {
            LaunchRequest::Prompt => (false, false),
            LaunchRequest::Start {
                multiplexed,
                docker_launch,
            } => (multiplexed, docker_launch),
        };
        let prompt = matches!(request, LaunchRequest::Prompt);
        let role = self.role();
        if docker_launch && !matches!(role, Role::Continuation) {
            return None;
        }
        match role {
            Role::Viewer => return (!prompt).then_some(LaunchPath::Viewer),
            Role::Continuation if self.pane == PanePlacement::Docker && !prompt => {
                return Some(if docker_launch {
                    LaunchPath::Continuation
                } else {
                    LaunchPath::Viewer
                });
            }
            Role::Continuation => return None,
            Role::Resource if !mux => return None,
            Role::Ordinary | Role::Resource => {}
        }
        if matches!(self.pane, PanePlacement::Local | PanePlacement::Worker)
            && socket.filter(|s| !s.is_empty()) != self.socket.as_deref()
        {
            return None;
        }
        if matches!(role, Role::Resource) {
            return Some(LaunchPath::Resource(self.socket.clone()));
        }
        match self.pane {
            PanePlacement::Local if mux => Some(LaunchPath::LocalMux),
            PanePlacement::Local => Some(LaunchPath::LocalPty),
            PanePlacement::Worker if prompt => Some(LaunchPath::WorkerPrompt(self.socket.clone()?)),
            PanePlacement::Worker => Some(LaunchPath::WorkerPane(self.socket.clone()?)),
            PanePlacement::Remote => (!prompt).then_some(LaunchPath::Remote),
            PanePlacement::Docker => (!prompt).then_some(LaunchPath::Docker),
        }
    }
}

impl LaunchPath {
    pub fn transport(&self) -> Option<Transport> {
        Some(match self {
            Self::Viewer => return None,
            Self::LocalPty => Transport::LocalPty,
            Self::LocalMux => Transport::LocalMux,
            Self::WorkerPane(_) | Self::WorkerPrompt(_) => Transport::NativeOrdinary,
            Self::Resource(_) => Transport::ProtectedResource,
            Self::Remote => Transport::Remote,
            Self::Docker | Self::Continuation => Transport::Docker,
        })
    }

    pub fn accepts_socket(&self, socket: Option<&str>) -> bool {
        let current = socket.filter(|s| !s.is_empty());
        match self {
            Self::WorkerPane(original) | Self::WorkerPrompt(original) => {
                current == Some(original.as_str())
            }
            Self::Resource(original) => current == original.as_deref(),
            Self::LocalMux | Self::LocalPty => current.is_none(),
            Self::Docker | Self::Continuation | Self::Remote => true,
            Self::Viewer => false,
        }
    }

    pub fn exports_generation(&self) -> bool {
        matches!(
            self,
            Self::LocalMux
                | Self::LocalPty
                | Self::WorkerPane(_)
                | Self::Resource(_)
                | Self::Continuation
        )
    }

    pub fn needs_pane(&self) -> bool {
        matches!(self, Self::WorkerPane(_) | Self::Resource(Some(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUX: LaunchRequest = LaunchRequest::Start {
        multiplexed: true,
        docker_launch: false,
    };

    #[test]
    fn adding_removing_or_replacing_a_broker_refuses_before_dispatch() {
        let local = LaunchPlacement::new(PanePlacement::Local, None, false, false, false);
        let worker = LaunchPlacement::new(
            PanePlacement::Worker,
            Some("original".into()),
            false,
            false,
            false,
        );
        for request in [LaunchRequest::Prompt, MUX] {
            assert!(local.select(request, Some("added")).is_none());
            assert!(worker.select(request, None).is_none());
            assert!(worker.select(request, Some("replacement")).is_none());
            let path = worker.select(request, Some("original")).unwrap();
            assert!(path.accepts_socket(Some("original")));
            assert!(!path.accepts_socket(Some("replacement")));
            assert_eq!(
                path.needs_pane(),
                matches!(request, LaunchRequest::Start { .. })
            );
        }
        assert_eq!(
            local.select(LaunchRequest::Prompt, None),
            Some(LaunchPath::LocalPty)
        );
        assert_eq!(local.select(MUX, Some("")), Some(LaunchPath::LocalMux));
    }

    #[test]
    fn a_viewer_cannot_publish_or_upgrade_to_a_provider_by_requesting_a_prompt() {
        let viewer = LaunchPlacement::new(
            PanePlacement::Worker,
            Some("original".into()),
            true,
            false,
            false,
        );
        let boxed = LaunchPlacement::new(PanePlacement::Docker, None, false, false, true);
        for original in [&viewer, &boxed] {
            let view = original.select(MUX, None).unwrap();
            assert_eq!(view.transport(), None);
            assert!(!view.exports_generation());
            assert!(original.select(LaunchRequest::Prompt, None).is_none());
        }
        let launch = LaunchRequest::Start {
            multiplexed: true,
            docker_launch: true,
        };
        assert!(viewer.select(launch, None).is_none());
        assert_eq!(boxed.select(launch, None), Some(LaunchPath::Continuation));
    }
}
