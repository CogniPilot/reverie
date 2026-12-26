//! Capture and monitor the original pane of a local Office wait.
use super::{input_identity::OfficeInputObject, terminal_registry::OfficeMuxRegistration};
use napi::{
    Status,
    bindgen_prelude::{ClassInstance, spawn},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::office_sessions::pane_waits::{
    PaneEnd, PaneMonitor, PaneObservation, PaneReads, PaneSubject, PaneWatches, WaitLease,
};
use tokio::time::Instant;

#[napi(object, object_to_js = false)]
pub struct OfficeWaitPane<'env> {
    pub session: ClassInstance<'env, OfficeInputObject>,
    pub mux: ClassInstance<'env, OfficeInputObject>,
    pub pane: Option<ClassInstance<'env, OfficeInputObject>>,
    pub registration: Option<ClassInstance<'env, OfficeMuxRegistration>>,
    pub name: String,
    pub pid: Option<i32>,
}

impl From<OfficeWaitPane<'_>> for PaneSubject {
    fn from(pane: OfficeWaitPane<'_>) -> Self {
        Self {
            session: pane.session.identity.clone(),
            mux: pane.mux.identity.clone(),
            pane: pane.pane.map(|pane| pane.identity.clone()),
            registration: pane.registration.map(|entry| entry.registration.clone()),
            name: pane.name,
            pid: pane.pid,
        }
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeWaitPaneReads(PaneReads<PaneSubject>);

#[napi]
impl OfficeWaitPaneReads {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn recent(&self, pane: OfficeWaitPane<'_>) -> Option<bool> {
        self.0.recent(&pane.into(), Instant::now())
    }

    #[napi]
    pub fn remember(&mut self, pane: OfficeWaitPane<'_>, dead: bool) {
        self.0.remember(pane.into(), Instant::now(), dead);
    }
}

#[napi]
pub struct OfficeWaitPaneLease(Option<WaitLease>);

#[napi]
impl OfficeWaitPaneLease {
    #[napi]
    pub fn close(&mut self) {
        self.0.take();
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeWaitPaneObservation {
    Pending,
    Exited,
    Retired,
}

impl From<OfficeWaitPaneObservation> for PaneObservation {
    fn from(observation: OfficeWaitPaneObservation) -> Self {
        match observation {
            OfficeWaitPaneObservation::Pending => Self::Pending,
            OfficeWaitPaneObservation::Exited => Self::Exited,
            OfficeWaitPaneObservation::Retired => Self::Retired,
        }
    }
}

type ObserveWaitPane = ThreadsafeFunction<(), OfficeWaitPaneObservation, (), Status, false, true>;

#[napi(object, object_from_js = false)]
pub struct OfficeWaitPaneEnd {
    pub ids: Vec<u32>,
    pub exited: bool,
}

impl From<PaneEnd> for OfficeWaitPaneEnd {
    fn from(end: PaneEnd) -> Self {
        Self {
            ids: end.ids,
            exited: end.exited,
        }
    }
}

type EndWaitPane =
    ThreadsafeFunction<OfficeWaitPaneEnd, (), OfficeWaitPaneEnd, Status, false, true>;

#[napi]
#[derive(Default)]
pub struct OfficeWaitPaneWatches(PaneWatches);

#[napi]
impl OfficeWaitPaneWatches {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn watch(
        &self,
        id: u32,
        pane: OfficeWaitPane<'_>,
        observe: ObserveWaitPane,
        finish: EndWaitPane,
    ) -> OfficeWaitPaneLease {
        let (lease, original) = self.0.attach(pane.into(), id);
        if let Some(original) = original {
            drop(spawn(monitor(original, observe, finish)));
        }
        OfficeWaitPaneLease(Some(lease))
    }

    #[napi(getter)]
    pub fn count(&self) -> u32 {
        self.0.count() as u32
    }

    #[napi]
    pub fn clear(&self) {
        self.0.clear();
    }
}

async fn monitor(original: PaneMonitor, observe: ObserveWaitPane, finish: EndWaitPane) {
    let observe = &observe;
    let observed = original
        .run(|| async {
            observe
                .call_async_catch(())
                .await
                .map_or(PaneObservation::Retired, Into::into)
        })
        .await;
    if let Some(end) = observed {
        let _ = finish.call_async_catch(end.into()).await;
    }
}
