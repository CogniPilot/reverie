//! Compose the shared lightweight session response from the live console observations.
use napi::{
    Error, Result,
    bindgen_prelude::{Either, Null, Object, Unknown, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::session_read::Tokens;

#[napi(object, object_to_js = false)]
pub struct SessionReadObservation<'env> {
    pub claude_session_id: Either<Null, Utf16String>,
    pub is_working: bool,
    pub watching: Either<Null, Utf16String>,
    pub pane_dialog: Either<Null, Utf16String>,
    pub last_prompt_time: f64,
    pub task_stats: Unknown<'env>,
    pub task_tree: Unknown<'env>,
}

#[napi(object)]
pub struct SessionReadBuffers {
    pub terminal_buffer_size: u32,
    pub text_output_size: u32,
    pub message_count: u32,
    pub max_terminal_buffer: u32,
    pub max_text_output: u32,
    pub max_messages: u32,
}

#[napi(object, object_from_js = false)]
struct SessionReadTokens {
    pub input: f64,
    pub output: f64,
    pub total: f64,
}

#[napi(object, object_from_js = false)]
struct SessionReadAutoClear {
    pub enabled: bool,
    pub threshold: f64,
}

#[napi(object, object_from_js = false)]
struct SessionReadNice {
    pub enabled: bool,
    pub nice_value: f64,
}

/// The caller supplies a fresh public snapshot, keeping its Node values in place.
/// Runtime observations add no terminal output or private persistence fields.
#[napi]
pub fn office_light_session_read<'env>(
    mut state: Object<'env>,
    observation: SessionReadObservation<'env>,
    buffers: SessionReadBuffers,
) -> Result<Object<'env>> {
    state.set("claudeSessionId", observation.claude_session_id)?;
    state.set("messageCount", buffers.message_count)?;
    state.set("isWorking", observation.is_working)?;
    state.set("watching", observation.watching)?;
    state.set("paneDialog", observation.pane_dialog)?;
    state.set("lastPromptTime", observation.last_prompt_time)?;
    state.set("bufferStats", buffers)?;
    state.set("taskStats", observation.task_stats)?;
    state.set("taskTree", observation.task_tree)?;
    add_summary(&mut state)?;
    Ok(state)
}

fn add_summary(state: &mut Object<'_>) -> Result<()> {
    let Tokens {
        input,
        output,
        total,
    } = Tokens::new(field(state, "inputTokens")?, field(state, "outputTokens")?);
    state.set(
        "tokens",
        SessionReadTokens {
            input,
            output,
            total,
        },
    )?;
    state.set(
        "autoClear",
        SessionReadAutoClear {
            enabled: field(state, "autoClearEnabled")?,
            threshold: field(state, "autoClearThreshold")?,
        },
    )?;
    state.set(
        "nice",
        SessionReadNice {
            enabled: field(state, "niceEnabled")?,
            nice_value: field(state, "niceValue")?,
        },
    )
}

fn field<T: napi::bindgen_prelude::FromNapiValue>(state: &Object<'_>, key: &str) -> Result<T> {
    state
        .get(key)?
        .ok_or_else(|| Error::from_reason(format!("Missing public session field {key}")))
}

const SESSION_LIST_TTL: std::time::Duration = std::time::Duration::from_secs(1);

#[napi]
#[derive(Default)]
pub struct OfficeSessionListCache {
    entry: Option<(
        std::time::Instant,
        reverie_contracts::session_read::SessionList,
    )>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeSessionListScope {
    pub owner: Utf16String,
    pub live_ids: Vec<Utf16String>,
}

#[napi]
impl OfficeSessionListCache {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn replace(&mut self, observations: String) -> Result<()> {
        let list = reverie_contracts::session_read::SessionList::from_observations(&observations)
            .ok_or_else(|| Error::from_reason("Invalid session list observations"))?;
        self.entry = Some((std::time::Instant::now(), list));
        Ok(())
    }

    #[napi]
    pub fn read(&self, scope: Option<OfficeSessionListScope>) -> Option<String> {
        let (captured, list) = self.entry.as_ref()?;
        if captured.elapsed() >= SESSION_LIST_TTL {
            return None;
        }
        let scope = scope.map(|value| {
            (
                value.owner.to_vec(),
                value.live_ids.into_iter().map(|id| id.to_vec()).collect(),
            )
        });
        Some(list.array(scope.as_ref().map(|(owner, ids)| (owner.as_slice(), ids))))
    }

    #[napi]
    pub fn clear(&mut self) {
        self.entry = None;
    }
}
