//! Apply one saved session to its original runtime around the transport startup.
//! Only the endpoint read and installed adapter effects leave the Office thread.
use reverie_contracts::js_json::Object;
use reverie_core::{
    live_sessions::{RestoreClaim, SessionSubject},
    session_environment::{EnvEntry, EnvironmentLaunchCheck, SessionEnvironment},
    session_tab::SessionTab,
    session_terminal::{
        RestoreTarget, RestoreTransport, SessionTerminal,
        runtime::{Runtime, RuntimeGeneration, launch::CustomModelRevision},
    },
};
use reverie_store::office_sessions::restore::{
    RestoreCompletion, RestoreEffects, RestorePreparation,
};
use std::{cell::RefCell, rc::Rc};

pub struct SettingsRestore {
    claim: RestoreClaim,
    effects: RestoreEffects,
    tab: Rc<RefCell<SessionTab>>,
    runtime: Rc<RefCell<Runtime>>,
    generation: RuntimeGeneration,
    transport: RestoreTransport,
    model: CustomModelRevision,
    environment: EnvironmentLaunchCheck,
}

impl SettingsRestore {
    pub fn new(
        saved: &Object,
        target: RestoreTarget,
        session: &SessionSubject,
        tab: Rc<RefCell<SessionTab>>,
        terminal: &SessionTerminal,
        environment: &SessionEnvironment,
    ) -> Result<Self, &'static str> {
        // Decode before superseding an accepted plan. A rejected record cannot
        // invalidate an outstanding endpoint read.
        let effects = RestoreEffects::new(saved, matches!(target, RestoreTarget::SurvivingPane))?;
        let (claim, runtime) = session.reserve_restore();
        let generation = runtime.borrow().generation();
        let model = runtime.borrow().launch().custom_model_revision();
        let transport = terminal.restore_transport(target);
        let environment = environment.capture_launch(environment_recipe());
        Ok(Self {
            claim,
            effects,
            tab,
            runtime,
            generation,
            model,
            transport,
            environment,
        })
    }

    fn binding_current(&self) -> bool {
        let runtime = self.runtime.borrow();
        self.claim.current()
            && runtime.generation_current(&self.generation)
            && runtime.launch().custom_model_current(&self.model)
    }

    /// A model rebuild can write configuration before returning its environment.
    /// Recheck the original input even before that first external effect.
    pub fn current(&self, terminal: &SessionTerminal, environment: &SessionEnvironment) -> bool {
        let transport_current = if self.effects.has_prepared() {
            terminal.restore_transport_current(&self.transport)
        } else {
            terminal.restore_transport_original(&self.transport)
        };
        self.binding_current()
            && transport_current
            && (!self.effects.requires_environment()
                || environment.launch_current(&self.environment, &environment_recipe()))
    }

    pub fn prepare(
        &mut self,
        terminal: &SessionTerminal,
        environment: &SessionEnvironment,
    ) -> Option<RestorePreparation> {
        if !self.current(terminal, environment) {
            return None;
        }
        self.effects
            .prepare(&mut self.tab.borrow_mut(), &mut self.runtime.borrow_mut())
    }

    pub fn confirm_model(
        &mut self,
        terminal: &SessionTerminal,
        environment: &mut SessionEnvironment,
        assign: Vec<EnvEntry>,
    ) -> bool {
        if !self.current(terminal, environment) {
            return false;
        }
        let mut runtime = self.runtime.borrow_mut();
        if !self.effects.confirm_model(
            &mut self.tab.borrow_mut(),
            &mut runtime,
            environment,
            assign,
        ) {
            return false;
        }
        self.model = runtime.launch().custom_model_revision();
        true
    }

    pub fn complete(&mut self, terminal: &SessionTerminal, now: f64) -> Option<RestoreCompletion> {
        if !self.binding_current() || !terminal.restore_transport_ready(&self.transport) {
            return None;
        }
        self.claim.with_usage(|usage| {
            self.effects
                .complete(&mut self.tab.borrow_mut(), usage, now)
        })
    }
}

fn environment_recipe() -> Vec<u16> {
    "saved-custom-model".encode_utf16().collect()
}

#[cfg(test)]
mod tests;
