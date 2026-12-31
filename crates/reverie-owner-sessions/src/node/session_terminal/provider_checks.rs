use super::{OfficeInputIdentity, OfficeSessionTerminal};
use crate::node::provider_recovery::{
    self, OfficeProviderCheck, OfficeProviderDecision, OfficeProviderReading,
};
use napi::{
    Error, Result,
    bindgen_prelude::{Either, Env, PromiseRaw, Unknown},
};
use napi_derive::napi;
use reverie_core::session_terminal::provider::{
    Check, Claim, Decision, EffectDenial, HeldReason, Step,
};
use std::sync::Arc;
use tokio::sync::watch;

const SUPERSEDED: Decision = Decision::Held(HeldReason::PaneChanged);
type Delivery = Option<Arc<Result<Decision>>>;

pub(super) struct PendingProviderCheck {
    check: Check,
    delivery: watch::Sender<Delivery>,
}

impl PendingProviderCheck {
    fn new(check: Check) -> Self {
        let (delivery, _) = watch::channel(None);
        Self { check, delivery }
    }

    fn subscribe<'env>(&self, env: &'env Env) -> Result<PromiseRaw<'env, OfficeProviderDecision>> {
        let mut delivery = self.delivery.subscribe();
        env.spawn_future(async move {
            if delivery.changed().await.is_err() {
                return Ok(SUPERSEDED.into());
            }
            let frame = delivery.borrow_and_update();
            match frame.as_deref() {
                Some(Ok(decision)) => Ok((*decision).into()),
                Some(Err(error)) => Err(error.try_clone().unwrap_or_else(|failure| failure)),
                None => Ok(SUPERSEDED.into()),
            }
        })
    }

    fn deliver(self, decision: Result<Decision>) {
        let _ = self.delivery.send_replace(Some(Arc::new(decision)));
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeProviderRead<'env> {
    pub capture: Option<OfficeProviderCheck>,
    pub result: PromiseRaw<'env, OfficeProviderDecision>,
}

type AutoStep<'env> = Either<OfficeProviderDecision, OfficeProviderRead<'env>>;

#[napi(string_enum = "kebab-case")]
pub enum OfficeProviderEffect {
    Admitted,
    BoxedRecovery,
    Provider,
    Input,
    EmployeeRecovery,
    InitialLaunch,
}

#[napi]
impl OfficeSessionTerminal {
    #[napi(getter)]
    pub fn can_check_provider_policy(&self) -> bool {
        self.terminal.can_check_provider_policy()
    }

    #[napi]
    pub fn provider_effect(
        &self,
        initial_allowed: bool,
        boxed_recovery: bool,
    ) -> OfficeProviderEffect {
        match self
            .terminal
            .check_provider_effect(initial_allowed, boxed_recovery)
        {
            Ok(()) => OfficeProviderEffect::Admitted,
            Err(EffectDenial::BoxedRecovery) => OfficeProviderEffect::BoxedRecovery,
            Err(EffectDenial::Provider) => OfficeProviderEffect::Provider,
            Err(EffectDenial::Input) => OfficeProviderEffect::Input,
            Err(EffectDenial::EmployeeRecovery) => OfficeProviderEffect::EmployeeRecovery,
            Err(EffectDenial::InitialLaunch) => OfficeProviderEffect::InitialLaunch,
        }
    }

    #[napi]
    pub fn replace_provider_hold(&mut self, kind: Option<String>) -> Result<()> {
        self.terminal
            .replace_provider_hold(provider_recovery::hold_kind(kind.as_deref())?);
        self.supersede_provider_reply();
        Ok(())
    }

    #[napi(getter)]
    pub fn provider_hold_kind(&self) -> Option<String> {
        self.terminal
            .provider_hold_kind()
            .map(provider_recovery::hold_label)
    }

    #[napi(getter)]
    pub fn has_provider_presence(&self) -> bool {
        self.terminal.has_provider_presence()
    }

    #[napi]
    pub fn provider_presence(
        &mut self,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> Option<String> {
        self.terminal
            .provider_presence(identity.and_then(OfficeInputIdentity::into_identity))
            .map(|presence| provider_recovery::presence_source(presence).into())
    }

    #[napi]
    pub fn admits_provider_input(
        &mut self,
        engine_view: bool,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> bool {
        self.terminal.admits_provider_input(
            engine_view,
            identity.and_then(OfficeInputIdentity::into_identity),
        )
    }

    #[napi(getter)]
    pub fn last_provider_check(&self) -> Option<OfficeProviderDecision> {
        self.terminal.last_provider_check().map(Into::into)
    }

    #[napi]
    pub fn take_provider_recheck(&mut self, now: f64, input_held: bool) -> Option<bool> {
        self.terminal.take_provider_recheck(now as u64, input_held)
    }

    #[napi]
    pub fn begin_provider_check(
        &mut self,
        observation: String,
        engine_view: bool,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> Result<Either<OfficeProviderDecision, OfficeProviderCheck>> {
        let claim = provider_recovery::claim(&observation)?;
        self.supersede_provider_reply();
        Ok(provider_recovery::step(self.terminal.begin_provider_check(
            claim,
            engine_view,
            identity.and_then(OfficeInputIdentity::into_identity),
        )))
    }

    #[napi]
    pub fn begin_automatic_provider_check<'env>(
        &mut self,
        env: &'env Env,
        engine_view: bool,
        identity: Option<OfficeInputIdentity<'_>>,
    ) -> Result<AutoStep<'env>> {
        if let Some(pending) = &self.provider_reply
            && self.terminal.provider_check_current(&pending.check)
        {
            return Ok(Either::B(OfficeProviderRead {
                capture: None,
                result: pending.subscribe(env)?,
            }));
        }
        self.supersede_provider_reply();
        let step = self.terminal.begin_provider_check(
            Claim::Auto,
            engine_view,
            identity.and_then(OfficeInputIdentity::into_identity),
        );
        match step {
            Step::Done(decision) => Ok(Either::A(decision.into())),
            Step::Read(check) => self.share_provider_read(env, check).map(Either::B),
        }
    }

    #[napi]
    pub fn finish_provider_check(
        &mut self,
        check: &OfficeProviderCheck,
        identity: Option<OfficeInputIdentity<'_>>,
        reading: Option<OfficeProviderReading>,
    ) -> OfficeProviderDecision {
        let decision = self.terminal.finish_provider_check(
            &check.check,
            identity.and_then(OfficeInputIdentity::into_identity),
            reading.map(Into::into),
        );
        if let Some(pending) = self.take_provider_reply(&check.check) {
            pending.deliver(Ok(decision));
        }
        decision.into()
    }

    #[napi]
    pub fn reject_provider_check(&mut self, check: &OfficeProviderCheck, error: Unknown<'_>) {
        self.terminal.discard_provider_check(&check.check);
        if let Some(pending) = self.take_provider_reply(&check.check) {
            pending.deliver(Err(Error::from_unknown_without_coercion(error)));
        }
    }
}

impl OfficeSessionTerminal {
    fn share_provider_read<'env>(
        &mut self,
        env: &'env Env,
        check: Check,
    ) -> Result<OfficeProviderRead<'env>> {
        let pending = PendingProviderCheck::new(check.clone());
        let result = match pending.subscribe(env) {
            Ok(result) => result,
            Err(error) => {
                self.terminal.discard_provider_check(&check);
                return Err(error);
            }
        };
        self.provider_reply = Some(pending);
        Ok(OfficeProviderRead {
            capture: Some(OfficeProviderCheck { check }),
            result,
        })
    }

    fn take_provider_reply(&mut self, check: &Check) -> Option<PendingProviderCheck> {
        self.provider_reply
            .take_if(|pending| pending.check.same_read(check))
    }

    pub(in crate::node) fn supersede_provider_reply(&mut self) {
        if let Some(pending) = self.provider_reply.take() {
            pending.deliver(Ok(SUPERSEDED));
        }
    }
}
