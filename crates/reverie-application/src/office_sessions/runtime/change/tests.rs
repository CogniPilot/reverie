use super::*;
use reverie_core::session_terminal::conversation::LaunchAliases;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn identity() -> std::rc::Rc<reverie_core::live_sessions::SessionIdentity> {
    reverie_core::live_sessions::SessionIdentity::new(
        text("office-session"),
        Default::default(),
        Some(text("owner")),
        Default::default(),
    )
}

fn conversation() -> ConversationOwner {
    ConversationOwner::new(
        LaunchAliases {
            session_id: text("office-session"),
            explicit_resume: None,
            omp_resume: None,
            codex_resume: None,
            configured_resume: None,
        },
        vec![text("original-thread")],
        false,
        Vec::new(),
    )
}

fn world() -> (RuntimeOwner, SessionEnvironment, ConversationOwner) {
    let owner = RuntimeOwner::new(text("claude"), true, None, None);
    let mut environment = SessionEnvironment::default();
    environment.select_account(vec![(text("CODEX_HOME"), text("old"))]);
    (owner, environment, conversation())
}

fn request() -> RecipeRequest {
    RecipeRequest {
        mode: text("codex"),
        accepts_prompts: true,
        source: text("subscription:"),
        previous_legacy_field: None,
        legacy: None,
        subscription: None,
        custom_model: None,
        model: None,
        effort: None,
        effort_field: None,
        environment: vec![(text("CODEX_HOME"), text("new"))],
    }
}

fn mode(owner: &RuntimeOwner) -> Vec<u16> {
    owner.shared().borrow().mode().to_vec()
}

fn account(environment: &SessionEnvironment) -> Option<Vec<u16>> {
    environment.get(&text("CODEX_HOME")).map(<[u16]>::to_vec)
}

#[test]
fn replacement_and_one_rollback_preserve_the_original_conversation_and_cache() {
    let (mut owner, mut env, mut conversation) = world();
    conversation
        .restore_prompt_cache(r#"{"warm":true,"compactedAt":123}"#)
        .unwrap();
    let mut change = owner.begin_runtime_change(identity().assignment(), &env, &conversation);
    change
        .replace_recipe(&mut owner, &mut env, &mut conversation, request())
        .unwrap();
    assert_eq!(mode(&owner), text("codex"));
    assert_eq!(account(&env), Some(text("new")));
    assert!(change.rollback(&mut owner, &mut env, &mut conversation));
    assert_eq!(mode(&owner), text("claude"));
    assert_eq!(account(&env), Some(text("old")));
    assert_eq!(
        conversation.selected().id(),
        Some(text("original-thread").as_slice())
    );
    assert_eq!(
        conversation.prompt_cache_json().as_deref(),
        Some(r#"{"warm":true,"compactedAt":123}"#)
    );
    assert!(!change.rollback(&mut owner, &mut env, &mut conversation));
}

#[test]
fn a_runtime_round_trip_rejects_the_original_before_decoding_new_options() {
    let (mut owner, mut env, mut conversation) = world();
    let mut change = owner.begin_runtime_change(identity().assignment(), &env, &conversation);
    owner.select(text("shell"), false);
    owner.select(text("claude"), true);
    let mut invalid = request();
    invalid.subscription = Some("{".into());
    assert_eq!(
        change.replace_recipe(&mut owner, &mut env, &mut conversation, invalid),
        Err(RuntimeChangeError::OriginalChanged)
    );
    assert_eq!(account(&env), Some(text("old")));
}

#[test]
fn invalid_options_or_a_foreign_conversation_do_not_partially_replace_the_recipe() {
    let (mut owner, mut env, mut original) = world();
    let mut change = owner.begin_runtime_change(identity().assignment(), &env, &original);
    let mut invalid = request();
    invalid.subscription = Some("{".into());
    assert_eq!(
        change.replace_recipe(&mut owner, &mut env, &mut original, invalid),
        Err(RuntimeChangeError::InvalidOptions)
    );
    let mut foreign = conversation();
    assert_eq!(
        change.replace_recipe(&mut owner, &mut env, &mut foreign, request()),
        Err(RuntimeChangeError::WrongConversation)
    );
    assert_eq!(mode(&owner), text("claude"));
    assert_eq!(account(&env), Some(text("old")));
    assert_eq!(
        original.selected().id(),
        Some(text("original-thread").as_slice())
    );
}

#[test]
fn a_later_environment_transaction_prevents_rollback_from_overwriting_it() {
    let (mut owner, mut env, mut conversation) = world();
    let mut change = owner.begin_runtime_change(identity().assignment(), &env, &conversation);
    change
        .replace_recipe(&mut owner, &mut env, &mut conversation, request())
        .unwrap();
    let _later = env.capture_rollback();
    env.select_account(vec![(text("CODEX_HOME"), text("later"))]);
    assert!(!change.rollback(&mut owner, &mut env, &mut conversation));
    assert_eq!(mode(&owner), text("codex"));
    assert_eq!(account(&env), Some(text("later")));
}

#[test]
fn account_rollback_preserves_later_thread_and_cache_but_retires_pending_reads() {
    let (mut owner, mut env, mut conversation) = world();
    let mut change = owner.begin_runtime_change(identity().assignment(), &env, &conversation);
    change
        .refresh_account(
            &owner,
            &mut env,
            AccountRefresh {
                mode: text("claude"),
                source: text("subscription:"),
                subscription: None,
                environment: vec![(text("CODEX_HOME"), text("fresh"))],
            },
        )
        .unwrap();
    let pending = owner.generation();
    owner
        .shared()
        .borrow_mut()
        .set_resume_id(Some(text("later")));
    conversation.observe(text("later"), true);
    conversation
        .restore_prompt_cache(r#"{"warm":true,"compactedAt":123}"#)
        .unwrap();
    assert!(change.rollback(&mut owner, &mut env, &mut conversation));
    assert_eq!(account(&env), Some(text("old")));
    assert!(!owner.generation_current(&pending));
    assert_eq!(
        owner.shared().borrow().resume_id(),
        Some(text("later").as_slice())
    );
    assert_eq!(conversation.selected().id(), Some(text("later").as_slice()));
    assert_eq!(
        conversation.prompt_cache_json().as_deref(),
        Some(r#"{"warm":true,"compactedAt":123}"#)
    );
    assert!(!change.rollback(&mut owner, &mut env, &mut conversation));
}

#[test]
fn account_refresh_keeps_the_original_mode_and_source_and_rejects_a_changed_environment() {
    let (owner, mut env, conversation) = world();
    let mut change = owner.begin_runtime_change(identity().assignment(), &env, &conversation);
    env.select_account(vec![(text("CODEX_HOME"), text("later"))]);
    assert_eq!(
        change.refresh_account(
            &owner,
            &mut env,
            AccountRefresh {
                mode: text("claude"),
                source: text("subscription:"),
                subscription: None,
                environment: vec![(text("CODEX_HOME"), text("must-not-write"))],
            }
        ),
        Err(RuntimeChangeError::OriginalChanged)
    );
    assert_eq!(account(&env), Some(text("later")));
}
