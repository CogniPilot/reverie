use super::*;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn setup() -> SessionCreation {
    SessionCreation {
        identity: IdentityCreation {
            id: text("original"),
            origin: SessionOrigin {
                parent_session_id: Some(text("original")),
                ..SessionOrigin::default()
            },
            owner: Some(text("owner")),
        },
        runtime: RuntimeCreation {
            mode: text("claude"),
            accepts_prompts: true,
            resume_id: Some(text("resumed")),
            priority: None,
        },
        placement: SessionConfiguration {
            use_mux: true,
            docker: false,
            remote: false,
            worker_socket: None,
            resource_launch: false,
            remote_viewer: false,
            discovered: false,
            docker_continuation: false,
            restored_hold: false,
            restored_unconfirmed_input: false,
        },
        tab: TabCreation {
            name: text("w1-original"),
            source: None,
        },
        conversation: ConversationCreation {
            omp_resume: Some(text("lower-priority-alias")),
            codex_resume: None,
            configured_resume: None,
            chain: Vec::new(),
            pending: false,
            threads: Vec::new(),
        },
    }
}

#[test]
fn controls_follow_the_original_identity_and_runtime_after_creation() {
    let mut parts = setup().create(RegisteredUsage::default()).unwrap();
    assert_eq!(parts.identity.origin().parent_session_id, None);
    assert_eq!(parts.controls.subject.id(), parts.identity.id());
    assert_eq!(
        parts.conversation.selected().id(),
        Some(text("resumed").as_slice())
    );
    let (_, bound_runtime) = parts.controls.subject.reserve_restore();
    assert!(Rc::ptr_eq(&bound_runtime, &parts.runtime.shared()));
    let generation = parts.runtime.generation();
    parts.runtime.select(text("shell"), false);
    parts.identity.set_owner(Some(text("replacement-owner")));
    assert_eq!(parts.controls.subject.mode(), text("shell"));
    assert_eq!(
        parts.controls.subject.owner(),
        Some(text("replacement-owner"))
    );
    assert!(!parts.runtime.generation_current(&generation));
    assert_eq!(parts.tab.borrow().name(), text("w1-original").as_slice());
}

#[test]
fn separate_session_graphs_never_share_authority_or_accept_conflicting_placement() {
    let mut first = setup().create(RegisteredUsage::default()).unwrap();
    let second = setup().create(RegisteredUsage::default()).unwrap();
    first.identity.set_owner(None);
    first.runtime.select(text("shell"), false);
    assert_eq!(second.controls.subject.owner(), Some(text("owner")));
    assert_eq!(second.controls.subject.mode(), text("claude"));
    assert!(!first.conversation.same_session(&second.conversation));
    let mut invalid = setup();
    invalid.placement.remote = true;
    assert!(matches!(
        invalid.create(RegisteredUsage::default()),
        Err(CreationError::InconsistentPlacement)
    ));
}
