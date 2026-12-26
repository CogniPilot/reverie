//! The console supplies a provider recipe to the native settings transaction.
use super::provider_hooks::OfficeWorkspaceHookPreparation;
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::workspace_hook_settings::{Edit, Provider, codex_trust, recipe};
use reverie_core::provider_hooks::Configuration;
use reverie_host::workspace_settings::{self, Failure, Outcome};
use std::path::PathBuf;

#[napi(object, object_to_js = false)]
pub struct OfficeHookContextScripts {
    pub memory: String,
    pub start: String,
    pub submit: String,
    pub post_tool: String,
}

impl OfficeHookContextScripts {
    fn scripts(&self) -> recipe::ContextScripts<'_> {
        recipe::ContextScripts {
            memory: &self.memory,
            start: &self.start,
            submit: &self.submit,
            post_tool: &self.post_tool,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeClaudeHookScripts {
    pub subagent_stop: String,
    pub rm_scope: String,
    pub background_wake: String,
    pub background_wake_timeout: u32,
}

#[napi]
pub fn office_claude_hook_recipe(
    context: OfficeHookContextScripts,
    scripts: OfficeClaudeHookScripts,
) -> Result<String> {
    encode_recipe(&claude_recipe(&context, &scripts))
}

fn claude_recipe<'a>(
    context: &OfficeHookContextScripts,
    scripts: &'a OfficeClaudeHookScripts,
) -> recipe::Recipe<'a> {
    let scripts = recipe::ClaudeScripts {
        subagent_stop: &scripts.subagent_stop,
        rm_scope: &scripts.rm_scope,
        background_wake: &scripts.background_wake,
        background_wake_timeout: scripts.background_wake_timeout,
    };
    recipe::claude(&context.scripts(), &scripts)
}

#[napi]
pub struct OfficeClaudeWorkspaceHookRecipe(String);

#[napi]
pub fn office_claude_workspace_hook_recipe(
    context: OfficeHookContextScripts,
    scripts: OfficeClaudeHookScripts,
) -> Result<OfficeClaudeWorkspaceHookRecipe> {
    claude_recipe(&context, &scripts)
        .encode_hooks()
        .map(OfficeClaudeWorkspaceHookRecipe)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_codex_hook_recipe(context: OfficeHookContextScripts) -> Result<String> {
    encode_recipe(&recipe::codex(&context.scripts()))
}

#[napi]
pub fn office_classify_codex_hook_trust(
    text: String,
    paths: Vec<Utf16String>,
    context: OfficeHookContextScripts,
) -> String {
    let paths = paths
        .into_iter()
        .map(|path| path.to_vec())
        .collect::<Vec<_>>();
    codex_trust::classify(&text, &paths, &recipe::codex(&context.scripts()))
}

#[napi]
pub fn office_codex_hook_trust_argument(trust: String) -> Option<String> {
    codex_trust::trust_argument(&trust)
}

#[napi]
pub fn office_codex_workspace_trust_argument(working_dir: Utf16String) -> Result<String> {
    codex_trust::workspace_trust_argument(&working_dir)
        .ok_or_else(|| Error::from_reason("Invalid Codex trust workspace"))
}

#[napi(object, object_from_js = false)]
pub struct OfficeCodexHooksSnapshot {
    pub text: String,
    pub real_root: Option<String>,
}

#[napi]
pub fn office_read_codex_workspace_hooks(workspace: String) -> AsyncTask<CodexHooksRead> {
    AsyncTask::new(CodexHooksRead(workspace.into()))
}

pub struct CodexHooksRead(PathBuf);

impl Task for CodexHooksRead {
    type Output = Option<workspace_settings::CodexHooksRead>;
    type JsValue = Option<OfficeCodexHooksSnapshot>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(workspace_settings::read_codex_hooks(&self.0))
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        Ok(result.map(|snapshot| OfficeCodexHooksSnapshot {
            text: snapshot.text,
            real_root: snapshot.real_root,
        }))
    }
}

fn encode_recipe(recipe: &recipe::Recipe<'_>) -> Result<String> {
    serde_json::to_string(recipe).map_err(|error| Error::from_reason(error.to_string()))
}

#[napi(object, object_from_js = false)]
pub struct OfficeWorkspaceSettingsResult {
    pub state: &'static str,
    pub reason: Option<&'static str>,
    pub malformed: bool,
    pub detail: Option<String>,
    pub errno: Option<i32>,
    pub preparation: Option<OfficeWorkspaceHookPreparation>,
}

#[napi]
pub fn office_edit_workspace_settings(
    workspace: String,
    request: String,
) -> Result<AsyncTask<WorkspaceSettingsEdit>> {
    let edit = serde_json::from_str(&request)
        .map_err(|_| Error::from_reason("Invalid workspace settings edit"))?;
    Ok(AsyncTask::new(WorkspaceSettingsEdit {
        path: workspace.into(),
        edit,
        proof_workspace: None,
    }))
}

#[napi]
pub fn office_prepare_claude_workspace_hooks(
    workspace: String,
    install: bool,
    recipe: &OfficeClaudeWorkspaceHookRecipe,
) -> AsyncTask<WorkspaceSettingsEdit> {
    AsyncTask::new(WorkspaceSettingsEdit {
        proof_workspace: Some(workspace.encode_utf16().collect()),
        path: workspace.into(),
        edit: Edit::Hooks {
            provider: Provider::Claude,
            install,
            generated: recipe.0.clone(),
        },
    })
}

#[napi]
pub fn office_prepare_selected_claude_profile(
    profile: String,
    working_dir: Utf16String,
    bypass_already_selected: bool,
) -> AsyncTask<SelectedClaudeProfileEdit> {
    AsyncTask::new(SelectedClaudeProfileEdit {
        profile: profile.into(),
        working_dir: working_dir.to_vec(),
        bypass_already_selected,
    })
}

pub struct SelectedClaudeProfileEdit {
    profile: PathBuf,
    working_dir: Vec<u16>,
    bypass_already_selected: bool,
}

impl Task for SelectedClaudeProfileEdit {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> Result<Self::Output> {
        workspace_settings::selected_claude::prepare(
            &self.profile,
            &self.working_dir,
            self.bypass_already_selected,
        )
        .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, (): Self::Output) -> Result<Self::JsValue> {
        Ok(())
    }
}

pub struct WorkspaceSettingsEdit {
    path: PathBuf,
    edit: Edit,
    proof_workspace: Option<Vec<u16>>,
}

impl Task for WorkspaceSettingsEdit {
    type Output = std::result::Result<Outcome, Failure>;
    type JsValue = OfficeWorkspaceSettingsResult;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(workspace_settings::apply(&self.path, &self.edit))
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        let preparation = self.preparation(&result);
        let (state, reason, malformed, detail, errno) = match result {
            Ok(Outcome::Completed) => ("completed", None, false, None, None),
            Ok(Outcome::OptedOut) => ("opted-out", None, false, None, None),
            Err(Failure::Refused(reason)) => ("refused", Some(reason), false, None, None),
            Err(Failure::Changed) => (
                "unconfirmed",
                Some("its provider settings changed during preparation"),
                false,
                None,
                None,
            ),
            Err(Failure::Malformed) => (
                "unconfirmed",
                Some("its provider settings are malformed"),
                true,
                None,
                None,
            ),
            Err(Failure::Io(error)) => (
                "unconfirmed",
                Some("its provider settings could not be prepared"),
                false,
                Some(error.to_string()),
                error.raw_os_error(),
            ),
        };
        Ok(OfficeWorkspaceSettingsResult {
            state,
            reason,
            malformed,
            detail,
            errno,
            preparation,
        })
    }
}

impl WorkspaceSettingsEdit {
    fn preparation(
        &mut self,
        result: &std::result::Result<Outcome, Failure>,
    ) -> Option<OfficeWorkspaceHookPreparation> {
        let workspace = self.proof_workspace.take()?;
        let configuration = match result {
            Ok(Outcome::Completed) => Configuration::Prepared,
            Ok(Outcome::OptedOut) => Configuration::OptedOut,
            Err(_) => return None,
        };
        Some(OfficeWorkspaceHookPreparation::observed(
            workspace,
            configuration,
        ))
    }
}
