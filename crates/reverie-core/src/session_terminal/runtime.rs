//! Identity and observations of the selected runtime on one Office session.
use crate::live_sessions::Revision;
use std::sync::Arc;

pub mod banner;
pub mod launch;
pub mod mode_switch;

#[derive(Clone, Copy)]
pub struct Priority {
    enabled: bool,
    nice_value: f64,
}

impl Default for Priority {
    fn default() -> Self {
        Self {
            enabled: false,
            nice_value: 10.0,
        }
    }
}

impl Priority {
    pub fn enabled(self) -> bool {
        self.enabled
    }

    pub fn nice_value(self) -> f64 {
        self.nice_value
    }
}

#[derive(Clone, Copy, Default)]
pub struct PriorityUpdate {
    pub enabled: Option<bool>,
    pub nice_value: Option<f64>,
}

#[derive(Clone)]
struct Selection {
    mode: Vec<u16>,
    accepts_prompts: bool,
    resume_id: Option<Vec<u16>>,
    version: Option<Vec<u16>>,
    launch: launch::LaunchSettings,
}

pub struct Runtime {
    selection: Selection,
    owner: Arc<()>,
    generation: Revision,
    priority: Priority,
    banner: banner::CliBanner,
}

pub struct RuntimeSnapshot {
    owner: Arc<()>,
    selection: Selection,
}

impl RuntimeSnapshot {
    pub fn mode(&self) -> &[u16] {
        &self.selection.mode
    }

    pub fn resume_id(&self) -> Option<&[u16]> {
        self.selection.resume_id.as_deref()
    }

    pub fn launch(&self) -> &launch::LaunchSettings {
        &self.selection.launch
    }
}

#[derive(Clone)]
pub struct RuntimeGeneration(Revision);

impl RuntimeGeneration {
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.0.same(&other.0)
    }

    pub(crate) fn current(&self) -> bool {
        self.0.current()
    }
}

/// The CLI and endpoint that an asynchronous configuration read belongs to.
/// Clearing a model or reselecting the same CLI also invalidates the read.
pub struct RuntimeSelection {
    generation: RuntimeGeneration,
    model: launch::CustomModelRevision,
}

pub struct VersionProbe(RuntimeGeneration);

impl Runtime {
    pub fn new(mode: Vec<u16>, accepts_prompts: bool, resume_id: Option<Vec<u16>>) -> Self {
        Self {
            selection: Selection {
                mode,
                accepts_prompts,
                resume_id,
                version: None,
                launch: launch::LaunchSettings::default(),
            },
            owner: Arc::new(()),
            generation: Revision::default(),
            priority: Priority::default(),
            banner: banner::CliBanner::default(),
        }
    }

    pub fn mode(&self) -> &[u16] {
        &self.selection.mode
    }

    pub fn accepts_prompts(&self) -> bool {
        self.selection.accepts_prompts
    }

    pub fn resume_id(&self) -> Option<&[u16]> {
        self.selection.resume_id.as_deref()
    }

    pub fn set_resume_id(&mut self, id: Option<Vec<u16>>) {
        self.selection.resume_id = id;
    }

    pub fn launch(&self) -> &launch::LaunchSettings {
        &self.selection.launch
    }

    pub fn launch_mut(&mut self) -> &mut launch::LaunchSettings {
        &mut self.selection.launch
    }

    pub fn keeps_launch_source(
        &self,
        mode: &[u16],
        key: &[u16],
        subscription: Option<&launch::source::Subscription>,
    ) -> bool {
        self.mode() == mode && self.launch().source_matches(key, subscription)
    }

    pub fn select(&mut self, mode: Vec<u16>, accepts_prompts: bool) {
        self.selection.mode = mode;
        self.selection.accepts_prompts = accepts_prompts;
        self.selection.version = None;
        self.retire_selection();
    }

    /// Revoke pending readers after an account rollback without rewinding
    /// thread or launch settings accepted while the refresh was in flight.
    pub fn retire_selection(&mut self) {
        self.generation.replace();
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        RuntimeSnapshot {
            owner: Arc::clone(&self.owner),
            selection: self.selection.clone(),
        }
    }

    pub fn restore(&mut self, snapshot: &RuntimeSnapshot) -> bool {
        if !self.owns_snapshot(snapshot) {
            return false;
        }
        self.selection = snapshot.selection.clone();
        self.retire_selection();
        true
    }

    pub fn owns_snapshot(&self, snapshot: &RuntimeSnapshot) -> bool {
        Arc::ptr_eq(&self.owner, &snapshot.owner)
    }

    pub fn version(&self) -> Option<&[u16]> {
        self.selection.version.as_deref()
    }

    pub fn generation(&self) -> RuntimeGeneration {
        RuntimeGeneration(self.generation.clone())
    }

    pub fn generation_current(&self, generation: &RuntimeGeneration) -> bool {
        self.generation.same(&generation.0)
    }

    pub fn capture_selection(&self) -> RuntimeSelection {
        RuntimeSelection {
            generation: self.generation(),
            model: self.launch().custom_model_revision(),
        }
    }

    pub fn selection_current(&self, selection: &RuntimeSelection) -> bool {
        self.generation_current(&selection.generation)
            && self.launch().custom_model_current(&selection.model)
    }

    pub fn version_probe(&self) -> Option<VersionProbe> {
        self.version()
            .is_none()
            .then(|| VersionProbe(self.generation()))
    }

    pub fn version_probe_current(&self, probe: &VersionProbe) -> bool {
        self.version().is_none() && self.generation_current(&probe.0)
    }

    pub fn observe_version(&mut self, version: Vec<u16>, probe: Option<&VersionProbe>) -> bool {
        if version.is_empty()
            || self.version().is_some()
            || probe.is_some_and(|probe| !self.version_probe_current(probe))
        {
            return false;
        }
        self.selection.version = Some(version);
        true
    }

    pub fn priority(&self) -> Priority {
        self.priority
    }

    pub fn update_priority(&mut self, update: PriorityUpdate) {
        if let Some(enabled) = update.enabled {
            self.priority.enabled = enabled;
        }
        if let Some(value) = update.nice_value {
            self.priority.nice_value = value.clamp(-20.0, 19.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Runtime,
        launch::{
            LaunchText,
            source::{LocalModel, Subscription},
        },
    };

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn selection_binds_both_the_cli_and_model_revision() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        let mut environment = crate::session_environment::SessionEnvironment::default();
        let before_clear = runtime.capture_selection();
        let version = runtime.version_probe().unwrap();
        assert!(runtime.selection_current(&before_clear));
        runtime
            .launch_mut()
            .replace_custom_model(&mut environment, None, Vec::new());
        assert!(!runtime.selection_current(&before_clear));
        assert!(runtime.version_probe_current(&version));

        let after_clear = runtime.capture_selection();
        assert!(runtime.selection_current(&after_clear));
        runtime.select(units("shell"), false);
        runtime.select(units("claude"), true);
        assert!(!runtime.selection_current(&after_clear));
        assert!(!runtime.selection_current(&before_clear));
    }

    #[test]
    fn restoring_a_runtime_never_reopens_its_old_probe() {
        let mut runtime = Runtime::new(units("claude"), true, Some(units("original-thread")));
        let original = runtime.snapshot();
        let old_probe = runtime.version_probe().unwrap();
        runtime.select(units("shell"), false);
        assert!(!runtime.accepts_prompts());
        runtime.set_resume_id(None);
        let other_probe = runtime.version_probe().unwrap();
        assert!(runtime.restore(&original));
        assert_eq!(runtime.mode(), units("claude"));
        assert_eq!(
            runtime.resume_id(),
            Some(units("original-thread").as_slice())
        );
        assert!(runtime.accepts_prompts());
        for stale in [&old_probe, &other_probe] {
            assert!(!runtime.version_probe_current(stale));
            assert!(!runtime.observe_version(units("old"), Some(stale)));
        }
        let current = runtime.version_probe().unwrap();
        assert!(runtime.observe_version(units("2.1.27"), Some(&current)));
        assert!(!runtime.observe_version(units("older"), None));
    }

    #[test]
    fn a_snapshot_cannot_change_a_different_session() {
        let first = Runtime::new(units("claude"), true, None);
        let mut second = Runtime::new(units("shell"), false, None);
        let original_probe = second.version_probe().unwrap();
        assert!(!second.restore(&first.snapshot()));
        assert!(second.version_probe_current(&original_probe));
    }

    #[test]
    fn rollback_restores_the_original_launch_settings_with_the_runtime() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        assert_eq!(
            runtime.launch().text(LaunchText::ClaudeMode),
            Some(units("dangerously-skip-permissions").as_slice())
        );
        runtime
            .launch_mut()
            .set_text(LaunchText::Model, Some(units("old-model")));
        runtime
            .launch_mut()
            .set_provider(units("codexConfig"), Some(r#"{"model":"old"}"#.into()));
        let mut environment = crate::session_environment::SessionEnvironment::default();
        runtime.launch_mut().replace_custom_model(
            &mut environment,
            Some(LocalModel::new(
                r#"{"endpointId":"old-endpoint"}"#.into(),
                Some(units("old-endpoint")),
                vec![units("HOME")],
                Some(units("/old-model")),
                Some(units("custom/old-model")),
            )),
            Vec::new(),
        );
        let original = runtime.snapshot();
        runtime.select(units("codex"), true);
        runtime.launch_mut().set_text(LaunchText::Model, None);
        runtime
            .launch_mut()
            .set_provider(units("codexConfig"), None);
        runtime
            .launch_mut()
            .replace_custom_model(&mut environment, None, Vec::new());
        assert!(runtime.restore(&original));
        assert_eq!(
            runtime.launch().text(LaunchText::Model),
            Some(units("old-model").as_slice())
        );
        assert_eq!(
            runtime.launch().provider(&units("codexConfig")),
            Some(r#"{"model":"old"}"#)
        );
        assert_eq!(
            runtime.launch().custom_model().map(LocalModel::document),
            Some(r#"{"endpointId":"old-endpoint"}"#)
        );
        let model = runtime.launch().custom_model().unwrap();
        assert_eq!(model.environment_keys(), &[units("HOME")]);
        assert_eq!(model.config_dir(), Some(units("/old-model").as_slice()));
        assert_eq!(
            model.launch_model(),
            Some(units("custom/old-model").as_slice())
        );
    }

    #[test]
    fn launch_source_is_fenced_by_mode_endpoint_and_account_and_restores_with_the_recipe() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        let account = |id: &[u16], provider: &str, document: &str| {
            Subscription::new(document.into(), Some(id.to_vec()), Some(units(provider)))
        };
        let first = account(&[0xd800], "anthropic", r#"{"id":"\ud800","label":"First"}"#);
        let with_new_label = account(&[0xd800], "anthropic", r#"{"id":"\ud800","label":"New"}"#);
        let other_provider = account(&[0xd800], "openai", r#"{"id":"\ud800","label":"First"}"#);
        runtime.launch_mut().set_subscription(Some(first.clone()));
        let mut key = units("subscription:");
        key.push(0xd800);
        assert_eq!(runtime.launch().source_key(), key);
        assert!(runtime.keeps_launch_source(&units("claude"), &key, Some(&with_new_label)));
        assert!(!runtime.keeps_launch_source(&units("codex"), &key, Some(&first)));
        assert!(!runtime.keeps_launch_source(&units("claude"), &key, Some(&other_provider)));
        let original = runtime.snapshot();
        let mut environment = crate::session_environment::SessionEnvironment::default();
        runtime.launch_mut().replace_custom_model(
            &mut environment,
            Some(LocalModel::new(
                "{}".into(),
                Some(units("box")),
                Vec::new(),
                None,
                None,
            )),
            Vec::new(),
        );
        assert!(!runtime.keeps_launch_source(&units("claude"), &key, Some(&first)));
        assert!(runtime.keeps_launch_source(&units("claude"), &units("local:box"), Some(&first)));
        runtime.launch_mut().set_subscription(None);
        assert!(runtime.restore(&original));
        assert_eq!(runtime.launch().subscription(), Some(first.document()));
        assert!(runtime.keeps_launch_source(&units("claude"), &key, Some(&first)));
    }
}
