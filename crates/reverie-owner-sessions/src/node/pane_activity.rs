//! The paired console supplies observations to the Rust pane readers.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::terminal_composer::MAX_SCREEN_UNITS;
use reverie_pane_activity::{
    activity::{
        ACTIVITY_GAP_MS, ActivityStreak, IDLE_SILENCE_MS, WORKING_STREAK_MS, is_pane_quiet,
        is_sustained_activity, pane_working, signed_out_pane, track_activity_streak,
        watching_label, working_line,
    },
    cli_patterns::{CliScreenPatterns, compile_effective},
    display_model::read_screen_model,
};

mod dialog_watch;
mod live;
pub use dialog_watch::{OfficePaneDialogPoll, OfficePaneDialogWatch};
pub use live::{OfficePaneActivity, OfficePaneIdleStep};

fn entry(json: &str) -> Result<CliScreenPatterns, String> {
    let value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    compile_effective(&value).map_err(|error| error.to_string())
}

#[napi]
pub fn office_cli_screen_pattern_error(json: String) -> Option<String> {
    entry(&json).err()
}

#[napi(object)]
pub struct OfficePaneStatus {
    pub working: Option<bool>,
    pub watching: Option<String>,
    pub model: Option<String>,
}

#[napi]
pub struct OfficePaneRules(CliScreenPatterns);

#[napi]
impl OfficePaneRules {
    #[napi(constructor)]
    pub fn new(json: Option<String>) -> napi::Result<Self> {
        json.as_deref()
            .map_or_else(|| Ok(CliScreenPatterns::default()), entry)
            .map(Self)
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn read(&self, screen: Option<Utf16String>, cwd: String) -> OfficePaneStatus {
        let text = screen
            .filter(|screen| screen.len() <= MAX_SCREEN_UNITS)
            .map(|screen| String::from_utf16_lossy(&screen));
        let text = text.as_deref();
        OfficePaneStatus {
            working: text.map(|text| pane_working(text, &self.0)),
            watching: self
                .0
                .watching
                .as_ref()
                .and_then(|rule| watching_label(text, rule)),
            model: self
                .0
                .model
                .as_ref()
                .and_then(|rule| read_screen_model(text, rule, Some(&cwd))),
        }
    }

    #[napi]
    pub fn working_line(&self, text: Utf16String) -> bool {
        text.len() <= MAX_SCREEN_UNITS && working_line(&String::from_utf16_lossy(&text), &self.0)
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeActivityStreak(Option<ActivityStreak>);

#[napi]
impl OfficeActivityStreak {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn record(&mut self, now: f64) -> bool {
        self.0 = Some(track_activity_streak(self.0, now as u64, ACTIVITY_GAP_MS));
        is_sustained_activity(self.0, WORKING_STREAK_MS)
    }

    #[napi]
    pub fn can_mark_working(&self, last_activity_at: f64, now: f64, working: Option<bool>) -> bool {
        working != Some(false)
            && is_sustained_activity(self.0, WORKING_STREAK_MS)
            && !is_pane_quiet(last_activity_at as u64, now as u64, IDLE_SILENCE_MS)
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0 = None;
    }
}

#[napi]
pub fn office_pane_signed_out(screen: Utf16String) -> bool {
    if screen.len() > MAX_SCREEN_UNITS {
        return false;
    }
    // Only fixed footer text can match. A replacement character in unrelated
    // output leaves footer recognition and its line boundaries intact.
    signed_out_pane(Some(&String::from_utf16_lossy(&screen)))
}
