//! Project session-owned Bash tool observations and deliver their native deadlines.
use super::deadline::OfficePaneDeadline;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::bash_observer::{Observer, Tool};
use std::cmp::Ordering;
use tokio::sync::watch;

#[napi]
pub struct OfficeBashObserver {
    observer: Observer,
    session_id: String,
    enabled: bool,
    stopped: bool,
    next_id: u32,
    timer: Option<Timer>,
}

struct Timer {
    id: u32,
    at: f64,
    _cancel: watch::Sender<()>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeBashTool {
    pub id: String,
    pub session_id: String,
    pub command: Utf16String,
    pub file_paths: Vec<Utf16String>,
    pub timeout: Option<Utf16String>,
    pub started_at: f64,
    pub status: String,
}

impl OfficeBashTool {
    fn project(tool: Tool, session_id: &str) -> Self {
        Self {
            id: tool.id,
            session_id: session_id.into(),
            command: tool.command.into(),
            file_paths: tool.paths.into_iter().map(Into::into).collect(),
            timeout: tool.timeout.map(Into::into),
            started_at: tool.started,
            status: if tool.complete {
                "completed"
            } else {
                "running"
            }
            .into(),
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeTrackedPath {
    pub raw: Utf16String,
    pub normalized: Utf16String,
}

#[napi]
impl OfficeBashObserver {
    #[napi(constructor)]
    pub fn new(
        session_id: String,
        working: Utf16String,
        home: Utf16String,
        enabled: Option<bool>,
    ) -> Self {
        Self {
            observer: Observer::new(working.to_vec(), home.to_vec()),
            session_id,
            enabled: enabled.unwrap_or(true),
            stopped: false,
            next_id: 0,
            timer: None,
        }
    }

    #[napi]
    pub fn feed(
        &mut self,
        chunk: Utf16String,
        clean: bool,
        now: f64,
        monotonic: f64,
    ) -> Vec<OfficeBashTool> {
        if !self.enabled || self.stopped {
            return Vec::new();
        }
        self.observer
            .feed(&chunk, clean, now, monotonic, || {
                crate::random_identifier().ok()
            })
            .into_iter()
            .map(|tool| OfficeBashTool::project(tool, &self.session_id))
            .collect()
    }

    #[napi(getter)]
    pub fn enabled(&self) -> bool {
        self.enabled && !self.stopped
    }

    #[napi(setter)]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    #[napi]
    pub fn next_deadline(&mut self, monotonic: f64) -> Option<OfficePaneDeadline> {
        let at = self.observer.next_deadline()?;
        if self
            .timer
            .as_ref()
            .is_some_and(|timer| timer.at.total_cmp(&at) == Ordering::Equal)
        {
            return None;
        }
        let id = self.next_id.checked_add(1)?;
        self.next_id = id;
        let (cancel, deadline) =
            OfficePaneDeadline::start(id, (at - monotonic).ceil().max(0.0) as u64);
        self.timer = Some(Timer {
            id,
            at,
            _cancel: cancel,
        });
        Some(deadline)
    }

    #[napi]
    pub fn finish_deadline(&mut self, id: u32, monotonic: f64) -> Option<Vec<OfficeBashTool>> {
        if self.timer.as_ref()?.id != id {
            return None;
        }
        self.timer = None;
        self.observer.poll_update(monotonic).then(|| self.tools())
    }

    #[napi(getter)]
    pub fn working_dir(&self) -> Utf16String {
        self.observer.paths.working.clone().into()
    }

    #[napi(setter)]
    pub fn set_working_dir(&mut self, working: Utf16String) {
        self.observer.paths.working = working.to_vec();
    }

    #[napi]
    pub fn normalize(&self, path: Utf16String) -> Utf16String {
        self.observer.paths.normalize(&path).into()
    }

    #[napi]
    pub fn inside(&self, path: Utf16String) -> bool {
        self.observer.paths.inside(&path)
    }

    #[napi]
    pub fn equivalent(&self, left: Utf16String, right: Utf16String) -> bool {
        self.observer.paths.equivalent(&left, &right)
    }

    #[napi]
    pub fn deduplicate(&self, hints: Vec<Utf16String>) -> Vec<Utf16String> {
        self.observer
            .paths
            .deduplicate(hints.into_iter().map(|path| path.to_vec()).collect())
            .into_iter()
            .map(Into::into)
            .collect()
    }

    #[napi]
    pub fn tracks(&self, path: Utf16String) -> bool {
        self.observer.tracks(&path)
    }

    #[napi]
    pub fn tracked(&self) -> Vec<OfficeTrackedPath> {
        self.observer
            .tracked()
            .map(|hint| OfficeTrackedPath {
                raw: hint.to_vec().into(),
                normalized: self.observer.paths.normalize(hint).into(),
            })
            .collect()
    }

    #[napi]
    pub fn tools(&self) -> Vec<OfficeBashTool> {
        self.observer
            .tools()
            .cloned()
            .map(|tool| OfficeBashTool::project(tool, &self.session_id))
            .collect()
    }

    #[napi]
    pub fn clear(&mut self) {
        self.timer = None;
        self.observer.clear();
    }

    #[napi]
    pub fn stop(&mut self) {
        self.stopped = true;
        self.clear();
    }
}
