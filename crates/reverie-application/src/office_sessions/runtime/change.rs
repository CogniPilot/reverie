//! Keep runtime, environment and conversation rollback in one application transaction.
mod recipe;
#[cfg(test)]
mod tests;
pub use recipe::{decode_local_model, decode_subscription};
pub use reverie_contracts::session_runtime_api::change::{
    AccountRefresh, LegacyRecipe, RecipeRequest,
};

use super::RuntimeOwner;
use crate::office_sessions::conversation::ConversationOwner;
use recipe::PreparedRecipe;
use reverie_core::{
    live_sessions::Assignment,
    session_environment::{EnvironmentLaunchCheck, EnvironmentRollback, SessionEnvironment},
    session_terminal::runtime::{Runtime, RuntimeSelection, RuntimeSnapshot},
};

pub struct RuntimeChange {
    assignment: Assignment,
    before: RuntimeSnapshot,
    conversation: ConversationOwner,
    stage: Stage,
}

enum RollbackScope {
    Recipe,
    Account,
}

enum Stage {
    Captured {
        runtime: RuntimeSelection,
        environment: EnvironmentLaunchCheck,
    },
    Selected {
        scope: RollbackScope,
        runtime: RuntimeSelection,
        environment: EnvironmentRollback,
    },
    RolledBack,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RuntimeChangeError {
    OriginalChanged,
    InvalidOptions,
    WrongConversation,
    SourceChanged,
}

impl RuntimeChangeError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::OriginalChanged => "The original runtime selection changed",
            Self::InvalidOptions => "Invalid provider launch options",
            Self::WrongConversation => "The previous conversation belongs to another session",
            Self::SourceChanged => "Saved runtime source changed",
        }
    }
}

impl RuntimeOwner {
    pub fn begin_runtime_change(
        &self,
        assignment: Assignment,
        environment: &SessionEnvironment,
        conversation: &ConversationOwner,
    ) -> RuntimeChange {
        let runtime = self.runtime.borrow();
        RuntimeChange {
            assignment,
            before: runtime.snapshot(),
            conversation: conversation.clone(),
            stage: Stage::Captured {
                runtime: runtime.capture_selection(),
                environment: environment.capture_launch(Vec::new()),
            },
        }
    }
}

impl RuntimeChange {
    pub fn replace_recipe(
        &mut self,
        owner: &mut RuntimeOwner,
        environment: &mut SessionEnvironment,
        conversation: &mut ConversationOwner,
        recipe: RecipeRequest,
    ) -> Result<(), RuntimeChangeError> {
        let mut runtime = owner.runtime.borrow_mut();
        self.require_original(&runtime, environment)?;
        let prepared = PreparedRecipe::prepare(
            &runtime,
            &self.before,
            self.assignment.id(),
            &self.conversation,
            conversation,
            recipe,
        )?;
        let rollback = environment.capture_rollback();
        prepared.commit(&mut runtime, environment, conversation);
        self.stage = Stage::Selected {
            scope: RollbackScope::Recipe,
            runtime: runtime.capture_selection(),
            environment: rollback,
        };
        Ok(())
    }

    pub fn refresh_account(
        &mut self,
        owner: &RuntimeOwner,
        environment: &mut SessionEnvironment,
        request: AccountRefresh,
    ) -> Result<(), RuntimeChangeError> {
        let runtime = owner.runtime.borrow();
        self.require_original(&runtime, environment)?;
        let subscription = request.subscription.map(decode_subscription).transpose()?;
        if !runtime.keeps_launch_source(&request.mode, &request.source, subscription.as_ref()) {
            return Err(RuntimeChangeError::SourceChanged);
        }
        let rollback = environment.capture_rollback();
        environment.select_account(request.environment);
        self.stage = Stage::Selected {
            scope: RollbackScope::Account,
            runtime: runtime.capture_selection(),
            environment: rollback,
        };
        Ok(())
    }

    pub fn rollback(
        &mut self,
        owner: &mut RuntimeOwner,
        environment: &mut SessionEnvironment,
        conversation: &mut ConversationOwner,
    ) -> bool {
        let Stage::Selected {
            scope,
            runtime: selected,
            environment: rollback,
        } = &self.stage
        else {
            return false;
        };
        if !self.assignment.current()
            || !owner.runtime.borrow().selection_current(selected)
            || !conversation.same_session(&self.conversation)
            || !environment.restore(rollback)
        {
            return false;
        }
        match scope {
            RollbackScope::Recipe => {
                owner.restore(&self.before);
                *conversation = self.conversation.clone();
            }
            RollbackScope::Account => {
                // Only the environment was staged. Keep later observations of
                // the same provider, including its current thread and cache.
                owner.runtime.borrow_mut().retire_selection();
                owner.cancel_observations();
            }
        }
        self.stage = Stage::RolledBack;
        true
    }

    fn require_original(
        &self,
        runtime: &Runtime,
        environment: &SessionEnvironment,
    ) -> Result<(), RuntimeChangeError> {
        if let Stage::Captured {
            runtime: selected,
            environment: scope,
        } = &self.stage
            && self.assignment.current()
            && runtime.selection_current(selected)
            && environment.launch_current(scope, &[])
        {
            return Ok(());
        }
        Err(RuntimeChangeError::OriginalChanged)
    }
}
