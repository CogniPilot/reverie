//! Keep an in-flight runtime change's rollback capabilities together.
use super::OfficeSessionRuntime;
use super::launch::decode_subscription;
use crate::node::{
    session_conversation::OfficeSessionConversation,
    session_environment::{OfficeEnvEntry, OfficeEnvironmentLaunchCheck, OfficeSessionEnvironment},
};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_core::{
    session_environment::EnvironmentRollback,
    session_terminal::runtime::{Runtime, RuntimeSelection, RuntimeSnapshot},
};

pub mod recipe;
use recipe::{OfficeRuntimeRecipe, PreparedRecipe};

#[napi]
pub struct OfficeRuntimeChange {
    before: RuntimeSnapshot,
    conversation: OfficeSessionConversation,
    stage: Stage,
}

enum Stage {
    Captured {
        runtime: RuntimeSelection,
        environment: OfficeEnvironmentLaunchCheck,
    },
    Selected {
        runtime: RuntimeSelection,
        environment: EnvironmentRollback,
    },
    RolledBack,
}

#[napi(object, object_to_js = false)]
pub struct OfficeRuntimeAccountRefresh {
    pub mode: Utf16String,
    pub source: Utf16String,
    pub subscription: Option<String>,
    pub environment: Vec<OfficeEnvEntry>,
}

#[napi]
impl OfficeSessionRuntime {
    #[napi]
    pub fn begin_runtime_change(
        &self,
        environment: &OfficeSessionEnvironment,
        conversation: &OfficeSessionConversation,
    ) -> OfficeRuntimeChange {
        let runtime = self.runtime.borrow();
        OfficeRuntimeChange {
            before: runtime.snapshot(),
            conversation: conversation.capture(),
            stage: Stage::Captured {
                runtime: runtime.capture_selection(),
                environment: environment.capture_launch(Vec::new().into()),
            },
        }
    }
}

#[napi]
impl OfficeRuntimeChange {
    #[napi]
    pub fn replace_recipe(
        &mut self,
        runtime: &mut OfficeSessionRuntime,
        environment: &mut OfficeSessionEnvironment,
        conversation: &mut OfficeSessionConversation,
        recipe: OfficeRuntimeRecipe,
    ) -> Result<()> {
        let mut runtime = runtime.runtime.borrow_mut();
        self.require_original(&runtime, environment)?;
        let prepared = PreparedRecipe::prepare(
            &runtime,
            &self.before,
            &self.conversation,
            conversation,
            recipe,
        )?;
        let rollback = environment.capture_rollback();
        prepared.commit(&mut runtime, environment, conversation);
        self.stage = Stage::Selected {
            runtime: runtime.capture_selection(),
            environment: rollback,
        };
        Ok(())
    }

    #[napi]
    pub fn refresh_account(
        &mut self,
        runtime: &OfficeSessionRuntime,
        environment: &mut OfficeSessionEnvironment,
        request: OfficeRuntimeAccountRefresh,
    ) -> Result<()> {
        let runtime = runtime.runtime.borrow();
        self.require_original(&runtime, environment)?;
        let subscription = request.subscription.map(decode_subscription).transpose()?;
        if !runtime.keeps_launch_source(&request.mode, &request.source, subscription.as_ref()) {
            return Err(Error::from_reason("Saved runtime source changed"));
        }
        let rollback = environment.capture_rollback();
        environment.select_account(request.environment);
        self.stage = Stage::Selected {
            runtime: runtime.capture_selection(),
            environment: rollback,
        };
        Ok(())
    }

    #[napi]
    pub fn rollback(
        &mut self,
        runtime: &mut OfficeSessionRuntime,
        environment: &mut OfficeSessionEnvironment,
        conversation: &mut OfficeSessionConversation,
    ) -> bool {
        let Stage::Selected {
            runtime: selected,
            environment: rollback,
        } = &self.stage
        else {
            return false;
        };
        if !runtime.runtime.borrow().selection_current(selected)
            || !conversation.same_session(&self.conversation)
            || !environment.restore_rollback(rollback)
        {
            return false;
        }
        self.stage = Stage::RolledBack;
        runtime.restore_snapshot(&self.before);
        *conversation = self.conversation.capture();
        true
    }
}

impl OfficeRuntimeChange {
    fn require_original(
        &self,
        runtime: &Runtime,
        environment: &OfficeSessionEnvironment,
    ) -> Result<()> {
        if let Stage::Captured {
            runtime: selected,
            environment: scope,
        } = &self.stage
            && runtime.selection_current(selected)
            && environment.launch_current(scope, Vec::new().into())
        {
            return Ok(());
        }
        Err(Error::from_reason("The original runtime selection changed"))
    }
}
