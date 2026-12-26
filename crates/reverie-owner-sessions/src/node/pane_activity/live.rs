use crate::node::deadline::OfficePaneDeadline;
use napi::{
    Error, Result,
    bindgen_prelude::{Either3, Env, Null, PromiseRaw, Undefined, Unknown},
};
use napi_derive::napi;
use reverie_pane_activity::activity::{IdleCheck, IdleCheckStep, IdleWait, PaneActivity};
use tokio::sync::{oneshot, watch};

#[napi(object, object_from_js = false)]
pub struct OfficePaneIdleStep {
    pub action: String,
    pub next: Option<OfficePaneDeadline>,
}

#[napi]
#[derive(Default)]
pub struct OfficePaneActivity {
    activity: PaneActivity,
    check: IdleCheck,
    timer: Option<watch::Sender<()>>,
    probe: Option<PendingProbe>,
}

type ProbeValue = Either3<bool, Null, Undefined>;
type ProbeReply = Result<ProbeValue>;

struct PendingProbe {
    id: u32,
    listeners: Vec<oneshot::Sender<ProbeReply>>,
}

impl PendingProbe {
    fn add_listener(&mut self) -> oneshot::Receiver<ProbeReply> {
        self.listeners.retain(|listener| !listener.is_closed());
        let (sender, receiver) = oneshot::channel();
        self.listeners.push(sender);
        receiver
    }

    fn finish(self, reply: &ProbeReply) {
        for listener in self.listeners {
            let reply = match reply {
                Ok(value) => Ok(*value),
                Err(error) => Err(error.try_clone().unwrap_or_else(|failure| failure)),
            };
            let _ = listener.send(reply);
        }
    }
}

fn await_probe<'env>(
    env: &'env Env,
    receiver: oneshot::Receiver<ProbeReply>,
) -> Result<PromiseRaw<'env, ProbeValue>> {
    env.spawn_future(async move { receiver.await.unwrap_or(Ok(Either3::C(()))) })
}

#[napi]
impl OfficePaneActivity {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn working(&self) -> bool {
        self.activity.working()
    }

    #[napi]
    pub fn note_working(&mut self) -> bool {
        self.activity.note_working()
    }

    #[napi]
    pub fn note_idle(&mut self) {
        self.activity.note_idle();
    }

    #[napi(getter)]
    pub fn watching(&self) -> Option<String> {
        self.activity.watching().map(str::to_owned)
    }

    #[napi]
    pub fn clear_watching(&mut self) {
        self.activity.clear_watching();
    }

    #[napi(getter)]
    pub fn probe_working(&self) -> Option<bool> {
        self.activity.probe_working()
    }

    #[napi]
    pub fn begin_probe(&mut self, now: f64) -> Option<u32> {
        self.activity.begin_probe(now as u64)
    }

    #[napi(getter)]
    pub fn probe_in_flight(&self) -> bool {
        self.probe.is_some()
    }

    #[napi]
    pub fn share_probe<'env>(
        &mut self,
        env: &'env Env,
        id: u32,
    ) -> Result<Option<PromiseRaw<'env, ProbeValue>>> {
        if !self.activity.probe_current(id) || self.probe.is_some() {
            return Ok(None);
        }
        let mut probe = PendingProbe {
            id,
            listeners: Vec::new(),
        };
        let promise = await_probe(env, probe.add_listener())?;
        self.probe = Some(probe);
        Ok(Some(promise))
    }

    #[napi]
    pub fn join_probe<'env>(
        &mut self,
        env: &'env Env,
    ) -> Result<Option<PromiseRaw<'env, ProbeValue>>> {
        self.probe
            .as_mut()
            .map(|probe| await_probe(env, probe.add_listener()))
            .transpose()
    }

    #[napi]
    pub fn complete_probe(
        &mut self,
        id: u32,
        working: Option<bool>,
        watching: Option<String>,
    ) -> Option<bool> {
        self.activity.complete_probe(id, working, watching)
    }

    #[napi]
    pub fn cancel_probe(&mut self, id: u32) {
        self.settle_probe(id, Ok(Either3::C(())));
    }

    #[napi]
    pub fn resolve_probe(&mut self, id: u32, current: bool, working: Option<bool>) {
        let value = if current {
            working.map_or(Either3::B(Null), Either3::A)
        } else {
            Either3::C(())
        };
        self.settle_probe(id, Ok(value));
    }

    #[napi]
    pub fn reject_probe(&mut self, id: u32, error: Unknown<'_>) {
        self.settle_probe(id, Err(Error::from_unknown_without_coercion(error)));
    }

    #[napi]
    pub fn composer_seen(&mut self) -> Option<OfficePaneDeadline> {
        let wait = self.check.composer_seen()?;
        Some(self.schedule(wait))
    }

    #[napi]
    pub fn elapsed(
        &mut self,
        id: u32,
        last_activity_at: f64,
        now: f64,
    ) -> Option<OfficePaneIdleStep> {
        let step = self
            .check
            .elapsed(id, last_activity_at as u64, now as u64)?;
        self.timer = None;
        Some(self.reply(step))
    }

    #[napi]
    pub fn observed(
        &mut self,
        id: u32,
        current_observation: bool,
        working: Option<bool>,
        last_activity_at: f64,
        now: f64,
        starting: bool,
    ) -> Option<OfficePaneIdleStep> {
        let step = self.check.observed(
            id,
            current_observation.then_some(working),
            last_activity_at as u64,
            now as u64,
            starting || self.activity.working(),
        )?;
        Some(self.reply(step))
    }

    #[napi]
    pub fn discard_reads(&mut self) {
        self.check.cancel();
        self.activity.discard_probes();
        self.timer = None;
        if let Some(probe) = self.probe.take() {
            probe.finish(&Ok(Either3::C(())));
        }
    }

    fn settle_probe(&mut self, id: u32, reply: ProbeReply) {
        self.activity.cancel_probe(id);
        let Some(probe) = self.probe.take_if(|probe| probe.id == id) else {
            return;
        };
        probe.finish(&reply);
    }

    fn schedule(&mut self, wait: IdleWait) -> OfficePaneDeadline {
        let (cancel, deadline) = OfficePaneDeadline::start(wait.id, wait.delay_ms);
        self.timer = Some(cancel);
        deadline
    }

    fn reply(&mut self, step: IdleCheckStep) -> OfficePaneIdleStep {
        let (action, wait) = match step {
            IdleCheckStep::Read => ("read", None),
            IdleCheckStep::Retry(wait) => ("recheck", Some(wait)),
            IdleCheckStep::Working(wait) => ("working", Some(wait)),
            IdleCheckStep::AnnounceIdle => ("announce-idle", None),
            IdleCheckStep::AlreadyIdle => ("already-idle", None),
        };
        OfficePaneIdleStep {
            action: action.into(),
            next: wait.map(|wait| self.schedule(wait)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OfficePaneActivity, PendingProbe};
    use napi::bindgen_prelude::Either3;
    use tokio::sync::oneshot::error::TryRecvError;

    fn share(activity: &mut OfficePaneActivity, id: u32) {
        activity.probe = Some(PendingProbe {
            id,
            listeners: Vec::new(),
        });
    }

    #[test]
    fn listeners_share_only_the_original_probe_verdict() {
        let mut activity = OfficePaneActivity::new();
        let original = activity.begin_probe(100.0).unwrap();
        share(&mut activity, original);
        let pending = activity.probe.as_mut().unwrap();
        let mut first = pending.add_listener();
        let mut joined = pending.add_listener();
        assert!(matches!(first.try_recv(), Err(TryRecvError::Empty)));
        assert!(
            activity
                .complete_probe(original, Some(false), None)
                .is_some()
        );
        activity.resolve_probe(original, true, Some(false));
        assert!(matches!(
            first.try_recv().unwrap().unwrap(),
            Either3::A(false)
        ));
        assert!(matches!(
            joined.try_recv().unwrap().unwrap(),
            Either3::A(false)
        ));
        assert!(!activity.probe_in_flight());
    }

    #[test]
    fn replaced_probe_cannot_publish_to_the_new_frame() {
        let mut activity = OfficePaneActivity::new();
        let original = activity.begin_probe(100.0).unwrap();
        share(&mut activity, original);
        let mut old = activity.probe.as_mut().unwrap().add_listener();
        activity.discard_reads();
        assert!(matches!(old.try_recv().unwrap().unwrap(), Either3::C(())));

        let next = activity.begin_probe(100.0).unwrap();
        share(&mut activity, next);
        let mut replacement = activity.probe.as_mut().unwrap().add_listener();
        assert!(
            activity
                .complete_probe(original, Some(true), None)
                .is_none()
        );
        activity.resolve_probe(original, true, Some(true));
        assert!(matches!(replacement.try_recv(), Err(TryRecvError::Empty)));
        assert!(activity.complete_probe(next, None, None).is_some());
        activity.resolve_probe(next, true, None);
        assert!(matches!(
            replacement.try_recv().unwrap().unwrap(),
            Either3::B(_)
        ));
    }
}
