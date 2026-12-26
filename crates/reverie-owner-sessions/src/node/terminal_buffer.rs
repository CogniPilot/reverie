//! Node transport for the direct Rust terminal recording.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::terminal_startup::ClaudeStartup;
use reverie_core::terminal_buffer::TerminalBuffer;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

struct Recording {
    buffer: TerminalBuffer,
    attempt: u64,
    startup: ClaudeStartup<u64>,
}

#[napi]
pub struct OfficeTerminalBuffer {
    recording: Arc<Mutex<Recording>>,
}

#[napi]
pub struct OfficeTerminalStartup {
    recording: Arc<Mutex<Recording>>,
    attempt: u64,
}

#[napi]
impl OfficeTerminalBuffer {
    #[napi(constructor)]
    pub fn new(max_units: u32, trim_units: u32) -> Self {
        Self {
            recording: Arc::new(Mutex::new(Recording {
                buffer: TerminalBuffer::new(max_units as usize, trim_units as usize),
                attempt: 0,
                startup: ClaudeStartup::default(),
            })),
        }
    }

    #[napi(getter)]
    pub fn length(&self) -> f64 {
        self.lock().buffer.len() as f64
    }

    #[napi(getter)]
    pub fn value(&self) -> Utf16String {
        let recording = self.lock();
        recording.buffer.tail(recording.buffer.len()).into()
    }

    #[napi]
    pub fn tail(&self, units: u32) -> Utf16String {
        self.lock().buffer.tail(units as usize).into()
    }

    #[napi]
    pub fn append(&self, text: Option<Utf16String>) {
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            let mut recording = self.lock();
            recording.buffer.append(&text);
            recording.startup.changed();
        }
    }

    #[napi]
    pub fn replace(&self, text: Utf16String) {
        let mut recording = self.lock();
        recording.buffer.replace(&text);
        recording.startup.changed();
    }

    #[napi]
    pub fn watch_claude_startup(&self) -> Option<OfficeTerminalStartup> {
        let mut recording = self.lock();
        let attempt = recording.attempt.checked_add(1)?;
        recording.attempt = attempt;
        recording.startup.arm(attempt);
        Some(OfficeTerminalStartup {
            recording: Arc::clone(&self.recording),
            attempt,
        })
    }

    #[napi]
    pub fn clear(&self) {
        let mut recording = self.lock();
        recording.buffer.clear();
        recording.startup.changed();
    }
}

impl OfficeTerminalBuffer {
    fn lock(&self) -> MutexGuard<'_, Recording> {
        self.recording
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn recording(&self) -> TerminalBuffer {
        self.lock().buffer.clone()
    }
}

#[napi]
impl OfficeTerminalStartup {
    #[napi]
    pub fn cancel(&self) {
        self.recording
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .startup
            .cancel(&self.attempt);
    }

    #[napi]
    pub async fn wait(&self) -> bool {
        let watch = self
            .recording
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .startup
            .claim(&self.attempt);
        let Ok(watch) = watch else {
            return false;
        };
        watch
            .wait(
                || {
                    let mut recording = self
                        .recording
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let Recording {
                        buffer, startup, ..
                    } = &mut *recording;
                    startup.poll(&self.attempt, Some(buffer))
                },
                || self.cancel(),
            )
            .await
            .unwrap_or(false)
    }
}
