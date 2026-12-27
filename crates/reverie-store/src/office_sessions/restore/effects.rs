//! Apply one saved snapshot in order around a session's startup.
use super::{Object, Value, truthy};
use crate::office_sessions::launch_source;
use reverie_core::{
    session_environment::{EnvEntry, SessionEnvironment},
    session_tab::SessionTab,
    session_terminal::runtime::launch::source::LocalModel,
    session_terminal::runtime::{PriorityUpdate, Runtime},
    session_usage::{RestoreError, SessionUsage, Totals},
    token_maintenance::Mode,
};

enum Phase {
    Pending(Option<LocalModel>, PreSpawnSettings, History),
    AwaitingModel(LocalModel, PreSpawnSettings, History),
    Prepared(History),
    Applied,
}

pub enum RestorePreparation {
    Ready,
    RebuildModel(String),
}

struct PreSpawnSettings {
    image_watcher: Option<bool>,
    priority: PriorityUpdate,
}

struct History {
    automation: RestoredAutomation,
    pin: Pin,
    presentation: Presentation,
}

enum Pin {
    Preserve,
    Restore(f64),
    Stamp,
}

struct Presentation {
    usage: Option<Totals>,
    color: Option<String>,
    flicker_filter: Option<bool>,
}

pub struct RestoreEffects(Phase);

pub struct RestoreCompletion {
    pub automation: RestoredAutomation,
    pub usage_rejection: Option<(Totals, RestoreError)>,
}

pub struct RestoredAutomation {
    pub maintenance: Vec<RestoredMaintenance>,
    pub resume: Option<RestoredResume>,
}

pub struct RestoredMaintenance {
    pub mode: Mode,
    pub enabled: bool,
    pub threshold: Option<f64>,
    pub prompt: Option<Vec<u16>>,
}

pub struct RestoredResume {
    pub scheduled_at: Option<f64>,
}

impl RestoreEffects {
    pub fn new(saved: &Object, rearm_schedule: bool) -> Result<Self, &'static str> {
        Ok(Self(Phase::Pending(
            saved_model(saved)?,
            PreSpawnSettings::read(saved),
            History {
                automation: automation_settings(saved, rearm_schedule),
                pin: saved_pin(saved),
                presentation: Presentation {
                    usage: saved_usage(saved),
                    color: saved_color(saved),
                    flicker_filter: boolean(saved, "flickerFilterEnabled"),
                },
            },
        )))
    }

    /// A plan without a local model has no external work before startup.
    pub fn prepare(
        &mut self,
        tab: &mut SessionTab,
        runtime: &mut Runtime,
    ) -> Option<RestorePreparation> {
        let (model, settings, history) = match std::mem::replace(&mut self.0, Phase::Applied) {
            Phase::Pending(model, settings, history) => (model, settings, history),
            phase => {
                self.0 = phase;
                return None;
            }
        };
        Some(match model {
            None => {
                settings.apply(tab, runtime);
                self.0 = Phase::Prepared(history);
                RestorePreparation::Ready
            }
            Some(model) => {
                let document = model.document().to_owned();
                self.0 = Phase::AwaitingModel(model, settings, history);
                RestorePreparation::RebuildModel(document)
            }
        })
    }

    /// Completion consumes history, but the same launch client remains current.
    /// Only a prepared or completed plan may follow that client.
    pub fn has_prepared(&self) -> bool {
        matches!(self.0, Phase::Prepared(_) | Phase::Applied)
    }

    pub fn requires_environment(&self) -> bool {
        matches!(
            self.0,
            Phase::Pending(Some(_), ..) | Phase::AwaitingModel(..)
        )
    }

    pub fn confirm_model(
        &mut self,
        tab: &mut SessionTab,
        runtime: &mut Runtime,
        environment: &mut SessionEnvironment,
        assign: Vec<EnvEntry>,
    ) -> bool {
        match std::mem::replace(&mut self.0, Phase::Applied) {
            Phase::AwaitingModel(model, settings, history) => {
                settings.apply(tab, runtime);
                runtime
                    .launch_mut()
                    .replace_custom_model(environment, Some(model), assign);
                self.0 = Phase::Prepared(history);
                true
            }
            phase => {
                self.0 = phase;
                false
            }
        }
    }

    pub fn complete(
        &mut self,
        tab: &mut SessionTab,
        usage: &mut SessionUsage,
        now: f64,
    ) -> Option<RestoreCompletion> {
        match std::mem::replace(&mut self.0, Phase::Applied) {
            Phase::Prepared(after) => {
                match after.pin {
                    Pin::Preserve => {}
                    Pin::Restore(at) => tab.set_pin(true, at),
                    Pin::Stamp => tab.set_pin(true, now),
                }
                Some(RestoreCompletion {
                    automation: after.automation,
                    usage_rejection: after.presentation.apply(tab, usage),
                })
            }
            phase => {
                self.0 = phase;
                None
            }
        }
    }
}

impl Presentation {
    fn apply(
        self,
        tab: &mut SessionTab,
        usage: &mut SessionUsage,
    ) -> Option<(Totals, RestoreError)> {
        let usage_rejection = self.usage.and_then(|saved| {
            let result = usage.restore(saved);
            usage.seed_daily_baseline();
            result.err().map(|error| (saved, error))
        });
        if let Some(color) = self.color {
            tab.set_color(&color);
        }
        if let Some(enabled) = self.flicker_filter {
            tab.set_flicker_filter(enabled);
        }
        usage_rejection
    }
}

fn saved_model(saved: &Object) -> Result<Option<LocalModel>, &'static str> {
    let Some(value @ Value::Object(_)) = saved.get("__customModel") else {
        return Ok(None);
    };
    let mut document = String::new();
    reverie_contracts::js_json::stringify(value, &mut document);
    launch_source::local_model(document)
        .map(Some)
        .ok_or("Invalid provider launch options")
}

impl PreSpawnSettings {
    fn read(saved: &Object) -> Self {
        Self {
            image_watcher: boolean(saved, "imageWatcherEnabled"),
            priority: PriorityUpdate {
                enabled: boolean(saved, "niceEnabled"),
                nice_value: numeric(saved, "niceValue"),
            },
        }
    }

    fn apply(self, tab: &mut SessionTab, runtime: &mut Runtime) {
        runtime.update_priority(self.priority);
        if let Some(enabled) = self.image_watcher {
            tab.set_image_watcher(enabled);
        }
    }
}

fn automation_settings(saved: &Object, rearm_schedule: bool) -> RestoredAutomation {
    let maintenance = [Mode::Compact, Mode::Clear]
        .into_iter()
        .filter_map(|mode| maintenance(saved, mode))
        .collect();
    let resume = saved
        .get("autoResumeEnabled")
        .is_some_and(truthy)
        .then(|| RestoredResume {
            scheduled_at: rearm_schedule
                .then(|| numeric(saved, "autoResumeAt"))
                .flatten(),
        });
    RestoredAutomation {
        maintenance,
        resume,
    }
}

fn maintenance(saved: &Object, mode: Mode) -> Option<RestoredMaintenance> {
    let (enabled, threshold, prompt) = match mode {
        Mode::Compact => (
            "autoCompactEnabled",
            "autoCompactThreshold",
            saved
                .get("autoCompactPrompt")
                .and_then(|value| match value {
                    Value::String(prompt) => Some(prompt.clone()),
                    _ => None,
                }),
        ),
        Mode::Clear => ("autoClearEnabled", "autoClearThreshold", None),
    };
    if saved.get(enabled).is_none() && saved.get(threshold).is_none() {
        return None;
    }
    Some(RestoredMaintenance {
        mode,
        enabled: saved.get(enabled).is_some_and(truthy),
        threshold: numeric(saved, threshold),
        prompt,
    })
}

fn saved_pin(saved: &Object) -> Pin {
    if !saved.get("pinned").is_some_and(truthy) {
        return Pin::Preserve;
    }
    numeric(saved, "pinnedAt").map_or(Pin::Stamp, Pin::Restore)
}

fn saved_color(saved: &Object) -> Option<String> {
    let Value::String(color) = saved.get("color")? else {
        return None;
    };
    String::from_utf16(color).ok()
}

fn saved_usage(saved: &Object) -> Option<Totals> {
    let fields = ["inputTokens", "outputTokens", "totalCost"];
    fields
        .iter()
        .any(|field| saved.get(field).is_some())
        .then(|| Totals {
            input_tokens: numeric(saved, "inputTokens").unwrap_or_default(),
            output_tokens: numeric(saved, "outputTokens").unwrap_or_default(),
            total_cost: numeric(saved, "totalCost").unwrap_or_default(),
        })
}

fn boolean(saved: &Object, field: &str) -> Option<bool> {
    let Value::Bool(value) = saved.get(field)? else {
        return None;
    };
    Some(*value)
}

fn numeric(saved: &Object, field: &str) -> Option<f64> {
    let Value::Number(value) = saved.get(field)? else {
        return None;
    };
    Some(*value)
}

#[cfg(test)]
mod tests;
