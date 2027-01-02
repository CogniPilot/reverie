use crate::node::deadline::OfficePaneDeadline;
use napi::{
    Error, Result,
    bindgen_prelude::{Either3, Env, Null, PromiseRaw, Undefined, Unknown},
};
use napi_derive::napi;
use reverie_application::office_sessions::pane_activity::{IdleStep, PaneOwner};
use tokio::sync::oneshot;

#[napi(object, object_from_js = false)]
pub struct OfficePaneIdleStep {
    pub action: String,
    pub next: Option<OfficePaneDeadline>,
}

#[napi]
#[derive(Default)]
pub struct OfficePaneActivity {
    owner: PaneOwner,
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
        self.owner.working()
    }

    #[napi]
    pub fn note_working(&mut self) -> bool {
        self.owner.note_working()
    }

    #[napi]
    pub fn note_idle(&mut self) {
        self.owner.note_idle();
    }

    #[napi(getter)]
    pub fn watching(&self) -> Option<String> {
        self.owner.watching().map(str::to_owned)
    }

    #[napi]
    pub fn clear_watching(&mut self) {
        self.owner.clear_watching();
    }

    #[napi(getter)]
    pub fn probe_working(&self) -> Option<bool> {
        self.owner.probe_working()
    }

    #[napi]
    pub fn begin_probe(&mut self, now: f64) -> Option<u32> {
        self.owner.begin_probe(now as u64)
    }

    #[napi(getter)]
    pub fn probe_in_flight(&self) -> bool {
        self.owner.probe_in_flight()
    }

    #[napi]
    pub fn share_probe<'env>(
        &mut self,
        env: &'env Env,
        id: u32,
    ) -> Result<Option<PromiseRaw<'env, ProbeValue>>> {
        if !self.owner.share_probe(id) {
            return Ok(None);
        }
        let mut probe = PendingProbe {
            id,
            listeners: Vec::new(),
        };
        let promise = match await_probe(env, probe.add_listener()) {
            Ok(promise) => promise,
            Err(error) => {
                self.owner.unshare_probe(id);
                return Err(error);
            }
        };
        self.probe = Some(probe);
        Ok(Some(promise))
    }

    #[napi]
    pub fn join_probe<'env>(
        &mut self,
        env: &'env Env,
    ) -> Result<Option<PromiseRaw<'env, ProbeValue>>> {
        let shared = self.owner.join_probe();
        self.probe
            .as_mut()
            .filter(|probe| Some(probe.id) == shared)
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
        self.owner.complete_probe(id, working, watching)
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
        self.owner
            .composer_seen()
            .map(OfficePaneDeadline::from_observation)
    }

    #[napi]
    pub fn elapsed(
        &mut self,
        id: u32,
        last_activity_at: f64,
        now: f64,
    ) -> Option<OfficePaneIdleStep> {
        self.owner
            .elapsed(id, last_activity_at as u64, now as u64)
            .map(wire_step)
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
        self.owner
            .observed(
                id,
                current_observation,
                working,
                last_activity_at as u64,
                now as u64,
                starting,
            )
            .map(wire_step)
    }

    #[napi]
    pub fn discard_reads(&mut self) {
        let _ = self.owner.discard_reads();
        if let Some(probe) = self.probe.take() {
            probe.finish(&Ok(Either3::C(())));
        }
    }

    fn settle_probe(&mut self, id: u32, reply: ProbeReply) {
        if !self.owner.settle_probe(id) {
            return;
        }
        let Some(probe) = self.probe.take_if(|probe| probe.id == id) else {
            return;
        };
        probe.finish(&reply);
    }
}

fn wire_step(step: IdleStep) -> OfficePaneIdleStep {
    OfficePaneIdleStep {
        action: step.action.as_str().into(),
        next: step.next.map(OfficePaneDeadline::from_observation),
    }
}

#[cfg(test)]
mod tests {
    use super::{OfficePaneActivity, PendingProbe};
    use napi::bindgen_prelude::Either3;
    use tokio::sync::oneshot::error::TryRecvError;

    fn share(activity: &mut OfficePaneActivity, id: u32) {
        assert!(activity.owner.share_probe(id));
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
