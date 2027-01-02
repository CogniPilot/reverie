//! Apply admitted observations to the original conversation, prompt cache and terminal.
use crate::office_sessions::creation::SessionParts;
use reverie_contracts::terminal_lane_v1::session_graph::{
    ConversationReply as Answer, ConversationRequest as Request, Interactive, Reply,
    ResumeSource as Source, Thread,
};
use reverie_core::session_terminal::conversation::{
    Change, InteractiveLaunch, LaunchAliases, MuxLaunch, ResumeSource, SavedThread,
};

pub(super) fn dispatch(parts: &mut SessionParts, request: Request) -> Reply {
    match apply(parts, request) {
        Ok(value) => Reply::Conversation { value },
        Err(message) => Reply::Failure {
            failure: message.to_owned(),
        },
    }
}

fn apply(parts: &mut SessionParts, request: Request) -> Result<Answer, &'static str> {
    let owner = &mut parts.conversation;
    match request {
        Request::BeginSelection => owner.begin_selection(),
        Request::CancelSelection => owner.cancel_selection(),
        Request::UseLaunchAlias { id } => owner.use_launch_alias(id),
        Request::CompleteInteractiveLaunch { launch } => owner.complete_interactive_launch(
            interactive(parts.identity.id(), parts.identity.origin().remote, launch),
        ),
        Request::LaunchCandidates { explicit_resume } => {
            return Ok(Answer::Candidates {
                value: owner.launch_candidates(parts.identity.id().to_vec(), explicit_resume),
            });
        }
        Request::Observe { id, first_hand } => return Ok(changed(owner.observe(id, first_hand))),
        Request::ObserveRecovery { id, previous } => {
            return Ok(changed(owner.observe_recovery(id, previous)));
        }
        Request::ProviderHook {
            event,
            id,
            now,
            monotonic,
        } => {
            let outcome = owner.observe_provider_hook(
                &mut parts.controls.terminal,
                id.unwrap_or_default(),
                &event,
                now.value(),
                monotonic.value(),
            )?;
            return Ok(Answer::Hook {
                id_changed: outcome.id_changed,
                record_changed: outcome.record_changed,
                record_summary: outcome.record_summary,
            });
        }
        Request::RuntimeThreads => {
            return Ok(Answer::Threads {
                value: owner.selected().runtime_threads().map(thread).collect(),
            });
        }
        Request::RestorePromptCache { json } => owner
            .restore_prompt_cache(&json)
            .map_err(|error| error.message())?,
        Request::ReportPromptCache { json, now } => {
            return Ok(Answer::Reported {
                value: owner
                    .report_prompt_cache(&json, now.value())
                    .map_err(|error| error.message())?,
            });
        }
        Request::PromptCache => {
            return Ok(Answer::PromptCache {
                value: owner.prompt_cache_json(),
            });
        }
    }
    Ok(Answer::Done)
}

fn changed(value: Change) -> Answer {
    Answer::Change {
        id_changed: value.id_changed,
        tail_changed: value.tail_changed,
        record_changed: value.record_changed,
    }
}

fn thread((key, value): (&[u16], &SavedThread)) -> Thread {
    let key = key.to_vec();
    match value {
        SavedThread::Id(thread) => Thread::Id {
            key,
            thread: thread.clone(),
        },
        SavedThread::LegacyJson(json) => Thread::LegacyJson {
            key,
            json: json.clone(),
        },
    }
}

fn interactive(id: &[u16], remote: bool, launch: Interactive) -> InteractiveLaunch {
    InteractiveLaunch {
        aliases: LaunchAliases {
            session_id: id.to_vec(),
            explicit_resume: launch.explicit_resume,
            omp_resume: launch.omp_resume,
            codex_resume: launch.codex_resume,
            configured_resume: launch.configured_resume,
        },
        remote,
        mux: launch.mux.map(|mux| MuxLaunch {
            restored: mux.restored,
            respawned: mux.respawned,
            actual_resume: mux.actual_resume,
        }),
        resume_source: match launch.resume_source {
            Source::Configured => ResumeSource::Configured,
            Source::RuntimeSelected => ResumeSource::RuntimeSelected,
            Source::LegacyChain => ResumeSource::LegacyChain,
        },
    }
}
