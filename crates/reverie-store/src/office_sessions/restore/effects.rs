//! Apply one saved snapshot in order around a session's startup.
use super::{Object, Value, put, truthy};
use reverie_core::{
    session_tab::SessionTab,
    session_terminal::runtime::{PriorityUpdate, Runtime},
    session_usage::{RestoreError, SessionUsage, Totals},
    token_maintenance::Mode,
};

enum Phase {
    Pending(Preparation, History),
    Preparing(PreSpawnSettings, History),
    Prepared(History),
    Applied,
}

struct Preparation {
    effects: Object,
    settings: PreSpawnSettings,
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
    pub fn new(saved: &Object, rearm_schedule: bool) -> Self {
        Self(Phase::Pending(
            before_spawn(saved),
            History {
                automation: automation_settings(saved, rearm_schedule),
                pin: saved_pin(saved),
                presentation: Presentation {
                    usage: saved_usage(saved),
                    color: saved_color(saved),
                    flicker_filter: boolean(saved, "flickerFilterEnabled"),
                },
            },
        ))
    }

    pub fn take_preparation(&mut self) -> Option<Object> {
        match std::mem::replace(&mut self.0, Phase::Applied) {
            Phase::Pending(before, after) => {
                self.0 = Phase::Preparing(before.settings, after);
                Some(before.effects)
            }
            phase => {
                self.0 = phase;
                None
            }
        }
    }

    pub fn confirm_preparation(&mut self, tab: &mut SessionTab, runtime: &mut Runtime) -> bool {
        match std::mem::replace(&mut self.0, Phase::Applied) {
            Phase::Preparing(settings, after) => {
                runtime.update_priority(settings.priority);
                if let Some(enabled) = settings.image_watcher {
                    tab.set_image_watcher(enabled);
                }
                self.0 = Phase::Prepared(after);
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

fn before_spawn(saved: &Object) -> Preparation {
    let mut effects = Object::default();
    put(
        &mut effects,
        "customModel",
        saved
            .get("__customModel")
            .filter(|value| matches!(value, Value::Object(_))),
    );
    Preparation {
        effects,
        settings: PreSpawnSettings {
            image_watcher: boolean(saved, "imageWatcherEnabled"),
            priority: PriorityUpdate {
                enabled: boolean(saved, "niceEnabled"),
                nice_value: numeric(saved, "niceValue"),
            },
        },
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
