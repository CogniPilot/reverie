//! Project native transcript observations onto the paired console's event sinks.
use super::OfficeLiveSessions;
use napi::{
    Error, Result, Status,
    bindgen_prelude::{Utf16String, spawn},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::{Observation, Transcript};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::live_sessions::{LiveSessions, SessionRegistration};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::task::JoinHandle;

#[napi(object, object_from_js = false)]
pub struct OfficeTranscriptUpdate {
    pub watch: u32,
    pub events_json: String,
}

type Listener =
    ThreadsafeFunction<OfficeTranscriptUpdate, (), OfficeTranscriptUpdate, Status, false, true>;

#[derive(Default)]
pub(super) struct Watches {
    sequence: u32,
    entries: HashMap<Vec<u16>, Watch>,
}

struct Watch {
    number: u32,
    path: PathBuf,
    registration: SessionRegistration,
    task: JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Watches {
    pub(super) fn stop(&mut self, id: &[u16]) {
        self.entries.remove(id);
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(super) fn retain_current(&mut self, live: &LiveSessions) {
        self.entries
            .retain(|_, watch| live.registration_current(&watch.registration));
    }

    fn current(&self, live: &LiveSessions, id: &[u16]) -> Option<&Watch> {
        self.entries.get(id).filter(|watch| {
            live.registration_current(&watch.registration) && !watch.task.is_finished()
        })
    }

    fn start(
        &mut self,
        live: &LiveSessions,
        id: Vec<u16>,
        path: PathBuf,
        listener: Listener,
    ) -> Result<()> {
        if !path.is_absolute() {
            return Err(Error::from_reason("Expected an absolute transcript path"));
        }
        if self
            .current(live, &id)
            .is_some_and(|watch| watch.path == path)
        {
            return Ok(());
        }
        let Some(registration) = live.capture_registration(id.clone()) else {
            return Ok(());
        };
        let number = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| Error::from_reason("Transcript watch sequence is exhausted"))?;
        self.sequence = number;
        let transcript = Transcript::attach(path.clone());
        let task = spawn(relay(transcript, number, listener));
        self.entries.insert(
            id,
            Watch {
                number,
                path,
                registration,
                task,
            },
        );
        Ok(())
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn watch_transcript(
        &mut self,
        id: Utf16String,
        path: String,
        listener: Listener,
    ) -> Result<()> {
        self.1.start(&self.0, id.to_vec(), path.into(), listener)
    }

    #[napi]
    pub fn transcript_watch_current(&self, id: Utf16String, number: u32) -> bool {
        self.1
            .current(&self.0, &id)
            .is_some_and(|watch| watch.number == number)
    }

    #[napi]
    pub fn transcript_path(&self, id: Utf16String) -> Option<String> {
        self.1
            .current(&self.0, &id)
            .map(|watch| watch.path.to_string_lossy().into_owned())
    }

    #[napi]
    pub fn stop_transcript(&mut self, id: Utf16String) {
        self.1.stop(&id);
    }

    #[napi]
    pub fn stop_transcript_watches(&mut self) {
        self.1.clear();
    }
}

async fn relay(transcript: Transcript, watch: u32, listener: Listener) {
    let listener = Arc::new(listener);
    let deliveries = Arc::clone(&listener);
    let result = transcript
        .observe(move |events| publish(watch, Arc::clone(&deliveries), events))
        .await;
    if let Err(error) = result {
        publish(
            watch,
            listener,
            vec![Observation::ReadError(error.to_string())],
        )
        .await;
    }
}

async fn publish(watch: u32, listener: Arc<Listener>, events: Vec<Observation>) -> bool {
    let mut events_json = String::new();
    js_json::stringify(
        &Value::Array(events.into_iter().map(wire_event).collect()),
        &mut events_json,
    );
    listener
        .call_async_catch(OfficeTranscriptUpdate { watch, events_json })
        .await
        .is_ok()
}

fn wire_event(event: Observation) -> Value {
    let mut data = Object::default();
    let kind = match event {
        Observation::Complete => "complete",
        Observation::PlanMode => "planMode",
        Observation::ToolStart(tool) => {
            data.set("tool", Value::String(tool));
            "toolStart"
        }
        Observation::ToolEnd { tool, failed } => {
            data.set("tool", Value::String(tool));
            data.set("failed", Value::Bool(failed));
            "toolEnd"
        }
        Observation::UserPrompt(text) => {
            data.set("text", Value::String(text));
            "userPrompt"
        }
        Observation::ReadError(error) => {
            data.set("message", Value::String(error.encode_utf16().collect()));
            "readError"
        }
    };
    data.set("kind", Value::String(kind.encode_utf16().collect()));
    Value::Object(data)
}
