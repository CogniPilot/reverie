//! Initialize launch settings before publication, retaining preference completion
//! across the adapter's transient configuration projection for this exact runtime.
use super::{RuntimeOwner, change::RuntimeChangeError, launch::valid_json};
use reverie_contracts::cli_launch::{valid_claude_advisor, valid_claude_effort};
use reverie_core::{
    session_environment::{EnvEntry, SessionEnvironment},
    session_terminal::runtime::{Runtime, RuntimeSelection, launch::LaunchText},
};
use std::{cell::RefCell, rc::Rc, sync::Arc};

#[derive(Default)]
pub struct InitialLaunchSettings {
    pub model: Option<Vec<u16>>,
    pub claude_mode: Option<Vec<u16>>,
    pub allowed_tools: Option<Vec<u16>>,
    pub providers: Vec<InitialProvider>,
    pub overrides: Vec<InitialOverride>,
    pub effort: Option<Vec<u16>>,
    pub advisor_model: Option<Vec<u16>>,
}

pub struct InitialProvider {
    pub field: Vec<u16>,
    pub json: Option<String>,
}

pub struct InitialOverride {
    pub key: Vec<u16>,
    pub value: Option<Vec<u16>>,
}

struct PreparedProvider {
    field: Vec<u16>,
    json: Option<Arc<str>>,
}

struct PreparedEnvironment {
    assign: Vec<EnvEntry>,
    legacy_effort: Option<Vec<u16>>,
}

struct Preferences {
    effort: Option<Vec<u16>>,
    advisor_model: Option<Vec<u16>>,
}

pub struct LaunchSeed {
    runtime: Rc<RefCell<Runtime>>,
    selection: RuntimeSelection,
    preferences: Option<Preferences>,
}

impl RuntimeOwner {
    pub fn seed_launch(
        &mut self,
        environment: &mut SessionEnvironment,
        settings: InitialLaunchSettings,
    ) -> Result<LaunchSeed, RuntimeChangeError> {
        let providers = settings
            .providers
            .into_iter()
            .map(prepare_provider)
            .collect::<Result<Vec<_>, _>>()?;
        let restored = prepare_environment(settings.overrides)?;
        for (field, value) in [
            (LaunchText::Model, settings.model),
            (LaunchText::ClaudeMode, settings.claude_mode),
            (LaunchText::AllowedTools, settings.allowed_tools),
        ] {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                self.set_launch_text(field, Some(value));
            }
        }
        for provider in providers {
            self.runtime
                .borrow_mut()
                .launch_mut()
                .set_provider(provider.field, provider.json);
        }
        environment.update(Vec::new(), restored.assign);
        apply_preference(
            self,
            LaunchText::Effort,
            restored.legacy_effort,
            valid_claude_effort,
        );
        Ok(LaunchSeed {
            runtime: self.shared(),
            selection: self.generation(),
            preferences: Some(Preferences {
                effort: settings.effort,
                advisor_model: settings.advisor_model,
            }),
        })
    }
}

impl LaunchSeed {
    /// A different runtime cannot consume this completion. Once the original
    /// selection changes, its deferred preferences cannot be applied later.
    pub fn finish(&mut self, owner: &mut RuntimeOwner) -> bool {
        if !Rc::ptr_eq(&self.runtime, &owner.runtime) {
            return false;
        }
        let Some(preferences) = self.preferences.take() else {
            return false;
        };
        if !owner.generation_current(&self.selection) {
            return false;
        }
        apply_preference(
            owner,
            LaunchText::Effort,
            preferences.effort,
            valid_claude_effort,
        );
        apply_preference(
            owner,
            LaunchText::AdvisorModel,
            preferences.advisor_model,
            valid_claude_advisor,
        );
        true
    }
}

fn prepare_provider(provider: InitialProvider) -> Result<PreparedProvider, RuntimeChangeError> {
    Ok(PreparedProvider {
        field: provider.field,
        json: provider.json.map(valid_json).transpose()?,
    })
}

fn prepare_environment(
    overrides: Vec<InitialOverride>,
) -> Result<PreparedEnvironment, RuntimeChangeError> {
    let mut result = PreparedEnvironment {
        assign: Vec::new(),
        legacy_effort: None,
    };
    for entry in overrides {
        if entry
            .key
            .iter()
            .copied()
            .eq("CLAUDE_CODE_EFFORT_LEVEL".encode_utf16())
        {
            result.legacy_effort = entry.value;
        } else {
            let value = entry.value.ok_or(RuntimeChangeError::InvalidOptions)?;
            result.assign.push((entry.key, value));
        }
    }
    Ok(result)
}

fn apply_preference(
    owner: &mut RuntimeOwner,
    field: LaunchText,
    value: Option<Vec<u16>>,
    valid: fn(&str) -> bool,
) {
    let accepted = value
        .as_ref()
        .and_then(|value| String::from_utf16(value).ok())
        .is_some_and(|value| valid(&value));
    if accepted {
        owner.set_launch_text(field, value);
    }
}

#[cfg(test)]
mod tests;
