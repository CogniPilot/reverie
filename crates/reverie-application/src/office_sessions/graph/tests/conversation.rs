use super::*;
use crate::office_sessions::{creation::SessionCreation, graph::conversation::dispatch};
use wire::{ConversationReply as Answer, ConversationRequest as Action};

fn command(lane: &GraphLane, request: Action) -> wire::Reply {
    exchange(
        lane,
        Request::Conversation {
            handle: handle(1),
            request,
        },
    )
}

fn hook(event: &str, now: f64) -> Action {
    Action::ProviderHook {
        event: event.to_owned(),
        id: Some(vec![0xd800]),
        now: now.into(),
        monotonic: (now / 10.).into(),
    }
}

#[test]
fn only_valid_provider_events_touch_the_original_terminal_and_cache() {
    let mut parts = SessionCreation::from(config("original"))
        .create(Default::default())
        .unwrap();
    parts
        .conversation
        .restore_prompt_cache(r#"{"warm":true}"#)
        .unwrap();
    for event in ["chat_wake", "unknown"] {
        assert!(matches!(
            dispatch(&mut parts, hook(event, 10.)),
            wire::Reply::Failure { .. }
        ));
    }
    assert!(parts.conversation.prompt_cache_json().is_some());
    assert_eq!(parts.controls.terminal.last_submit_at(), 0.);
    assert_eq!(
        dispatch(&mut parts, hook("prompt_submitted", 100.)),
        wire::Reply::Conversation {
            value: Answer::Hook {
                id_changed: true,
                record_changed: true,
                record_summary: true
            }
        }
    );
    assert!(parts.conversation.prompt_cache_json().is_none());
    assert_eq!(
        parts.controls.terminal.context_reset().conversation_at,
        100.
    );
    assert_eq!(
        dispatch(&mut parts, hook("prompt_submitted", 200.)),
        wire::Reply::Conversation {
            value: Answer::Hook {
                id_changed: false,
                record_changed: false,
                record_summary: false
            }
        }
    );
    assert_eq!(parts.controls.terminal.last_submit_at(), 200.);
    assert_eq!(parts.controls.terminal.context_reset().count, 1);
}

#[test]
fn prompt_cache_rejections_preserve_evidence_and_a_new_selection_retires_it() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let raw = r#"{"warm":true,"compactedAt":123}"#;
    command(&lane, Action::RestorePromptCache { json: raw.into() });
    for action in [
        Action::RestorePromptCache { json: "{".into() },
        Action::ReportPromptCache {
            json: "null".into(),
            now: 10.0.into(),
        },
    ] {
        assert!(matches!(
            command(&lane, action),
            wire::Reply::Failure { .. }
        ));
        assert_eq!(
            command(&lane, Action::PromptCache),
            wire::Reply::Conversation {
                value: Answer::PromptCache {
                    value: Some(raw.into())
                }
            }
        );
    }
    command(&lane, Action::BeginSelection);
    assert_eq!(
        command(&lane, Action::PromptCache),
        wire::Reply::Conversation {
            value: Answer::PromptCache { value: None }
        }
    );
}

#[test]
fn mux_resume_preserves_utf16_and_only_the_original_session_is_a_launch_candidate() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    command(
        &lane,
        Action::CompleteInteractiveLaunch {
            launch: wire::Interactive {
                explicit_resume: None,
                omp_resume: None,
                codex_resume: None,
                configured_resume: None,
                mux: Some(wire::MuxResume {
                    restored: true,
                    respawned: true,
                    actual_resume: Some(vec![0xdfff]),
                }),
                resume_source: wire::ResumeSource::LegacyChain,
            },
        },
    );
    let wire::Reply::Snapshot { value } = exchange(&lane, Request::Read { handle: handle(1) })
    else {
        panic!()
    };
    assert_eq!(value.conversation, Some(vec![0xdfff]));
    assert_eq!(
        command(
            &lane,
            Action::LaunchCandidates {
                explicit_resume: Some(text("original"))
            }
        ),
        wire::Reply::Conversation {
            value: Answer::Candidates {
                value: vec![text("original")]
            }
        }
    );
}
