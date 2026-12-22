//! Standalone worker admission for the boxed Office.
mod agent;
mod chat;
mod goals;
mod hooks;
mod journal;
mod quotas;
mod recovery;
mod wake;
pub(super) use agent::{AgentProof, AgentRefusal};
pub(super) use quotas::QuotaProof;
pub(super) use wake::WorkerLane;

use super::{Reply, headers, json_reply, response_with_body};
pub(super) use chat::{
    ExactRoute as ExactChatRoute, PostTarget as ChatPostTarget, Route as ChatRoute,
};
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, body::Bytes, header, http::uri::Authority};
pub(super) use journal::{Route, WriteRoute};
use reverie_contracts::{boxed_provider::Pane, boxed_runtime::CONFIGURATION_PATH};
use reverie_core::office_access::employee;
use reverie_host::{
    engine_metadata::{
        BoxedProviderTarget, CancellationToken, LiveBoxedProvider, PackagedBoxedObserver,
    },
    office_worker_images::laptop::Image,
};
use reverie_owner_sessions::worker_requests::{RequestEvidence, WorkerRequest, WorkerRequests};
use reverie_store::{
    boxed_runtime::BoxedConfiguration, boxed_worker, terminal_receipts::InputOwner,
    worker_key::WorkerKey,
};
use serde_json::json;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use zeroize::Zeroize;

const IDENTITY: &str = "x-reverie-worker-identity";
const PARENT: &str = "x-reverie-parent-session";

pub(super) fn worker_headers_present(headers: &HeaderMap) -> bool {
    headers.contains_key(IDENTITY) || headers.contains_key(PARENT)
}
const DEADLINE: Duration = Duration::from_secs(3);
const RESTORING: &str = concat!(
    "Docker worker identity not ready: the office restarted and is still reconnecting to this laptop. ",
    "Nothing is wrong with the sign-in; try again in a minute."
);

#[derive(PartialEq, Eq)]
pub(super) struct PlanBox {
    pub deployment: String,
    pub box_id: String,
    pub worker_image: Image,
    pub source_images: Vec<String>,
}

pub(super) struct Workers {
    runtime: Option<Arc<Mutex<Runtime>>>,
    resources: Option<ResourceBox>,
    slot: Arc<Semaphore>,
}

/// The box of the boxed runtime, for the owner's box-wide resource decisions.
#[derive(Clone)]
pub(super) struct ResourceBox {
    root: PathBuf,
    data: Arc<InputOwner>,
    registry: Arc<Mutex<Registry>>,
}

impl ResourceBox {
    /// The identity of the box, while the runtime that names it is current.
    pub(super) fn id(&self) -> Option<String> {
        if !registry_current(&self.root, &self.data, &self.registry) {
            return None;
        }
        let registry = self.registry.lock().ok()?;
        let deployment = registry.config.configuration().deployment()?;
        box_identity(&registry, &deployment)
    }
}

/// The console's box identity: the instance and its deployment.
fn box_identity(registry: &Registry, deployment: &str) -> Option<String> {
    let placement = json!({ "instanceId": registry.key.instance_id(), "deployment": deployment });
    reverie_contracts::docker_worker_selection::digest(&placement.to_string()).ok()
}

struct Runtime {
    root: PathBuf,
    data: Arc<InputOwner>,
    registry: Arc<Mutex<Registry>>,
    credentials: WorkerRequests,
    observer: PackagedBoxedObserver,
    exact_reads: RefCell<chat::ExactReads>,
}

struct Registry {
    config: BoxedConfiguration,
    key: WorkerKey,
}

enum Preflight {
    Denied,
    Busy,
}

impl Preflight {
    fn reply(self) -> Reply {
        match self {
            Self::Denied => denied(),
            Self::Busy => unavailable(),
        }
    }
}

struct Admission {
    request: WorkerRequest,
    selected: boxed_worker::Candidate,
    target: BoxedProviderTarget,
}

struct Scope<'a> {
    runtime: &'a Runtime,
    presented: &'a Presented,
    admission: Admission,
    deadline: Instant,
}

impl Workers {
    pub(super) fn plan_box(&self) -> Option<PlanBox> {
        let runtime = self.runtime.as_ref()?.try_lock().ok()?;
        if !runtime.current() {
            return None;
        }
        let registry = runtime.registry.try_lock().ok()?;
        let configuration = registry.config.configuration();
        let deployment = configuration.deployment()?;
        let (image, manifest) = configuration.worker_image()?;
        let box_id = box_identity(&registry, &deployment)?;
        Some(PlanBox {
            deployment,
            box_id,
            worker_image: Image::new(image, manifest)?,
            source_images: configuration.source_images()?,
        })
    }

    /// The box the owner's resource decisions belong to. `None` unless this Office runs laptops.
    pub(super) fn resource_box(&self) -> Option<ResourceBox> {
        self.resources.clone()
    }

    pub(super) fn new(root: &Path, data: Arc<InputOwner>) -> Self {
        let runtime = Runtime::packaged(root, data);
        let resources = runtime.as_ref().map(|runtime| ResourceBox {
            root: runtime.root.clone(),
            data: runtime.data.clone(),
            registry: runtime.registry.clone(),
        });
        let runtime = runtime.map(|runtime| Arc::new(Mutex::new(runtime)));
        Self {
            runtime,
            resources,
            slot: Arc::new(Semaphore::new(1)),
        }
    }

    pub(super) async fn read(
        &self,
        route: Route,
        request: &HeaderMap,
        scheme: &'static str,
    ) -> Reply {
        let Some(presented) = Presented::read(request) else {
            return denied();
        };
        self.dispatch(move |runtime| {
            runtime
                .admit(scheme, &presented)
                .map_or_else(denied, |admission| {
                    Scope::new(runtime, &presented, admission).read(route)
                })
        })
        .await
    }

    async fn dispatch(&self, apply: impl FnOnce(&Runtime) -> Reply + Send + 'static) -> Reply {
        let Some(runtime) = self.runtime.clone() else {
            return denied();
        };
        let Ok(permit) = self.slot.clone().try_acquire_owned() else {
            return unavailable();
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            runtime
                .lock()
                .ok()
                .map_or_else(denied, |runtime| apply(&runtime))
        })
        .await
        .unwrap_or_else(|_| denied())
    }

    async fn admit_write(
        &self,
        headers: &HeaderMap,
        scheme: &'static str,
    ) -> Result<(Presented, Admission), Preflight> {
        let presented = Presented::read(headers).ok_or(Preflight::Denied)?;
        self.admit_presented(presented, scheme).await
    }

    async fn admit_presented(
        &self,
        presented: Presented,
        scheme: &'static str,
    ) -> Result<(Presented, Admission), Preflight> {
        let runtime = self.runtime.clone().ok_or(Preflight::Denied)?;
        tokio::task::spawn_blocking(move || {
            let runtime = runtime.try_lock().map_err(|_| Preflight::Busy)?;
            let admission = runtime.admit(scheme, &presented).ok_or(Preflight::Denied)?;
            Ok((presented, admission))
        })
        .await
        .unwrap_or(Err(Preflight::Busy))
    }
}

impl Runtime {
    fn packaged(root: &Path, data: Arc<InputOwner>) -> Option<Self> {
        if std::env::var("REVERIE_RUNTIME_BACKEND").as_deref() != Ok("boxed-docker-v1")
            || matches!(
                std::env::var("REVERIE_MULTIUSER").as_deref(),
                Ok("true" | "1")
            )
            || std::env::var_os("REVERIE_WORKER_SOCKET").is_some()
            || std::env::var_os("REVERIE_WORKER_VIEWER_SOCKET").is_some()
        {
            return None;
        }
        let root = root.canonicalize().ok()?;
        let config =
            BoxedConfiguration::open(Path::new(CONFIGURATION_PATH), selected_url().ok()?).ok()?;
        let key = WorkerKey::open_existing(&root.join("docker-runtime")).ok()?;
        let credentials = WorkerRequests::new(key.instance_id().to_owned(), key.key()?).ok()?;
        let observer = PackagedBoxedObserver::open().ok()?;
        Some(Self {
            root,
            data,
            registry: Arc::new(Mutex::new(Registry { config, key })),
            credentials,
            observer,
            exact_reads: RefCell::default(),
        })
    }

    fn admit(&self, scheme: &str, presented: &Presented) -> Option<Admission> {
        if !self.current()
            || !self
                .registry
                .lock()
                .is_ok_and(|registry| presented.at_office(scheme, &registry.config))
        {
            return None;
        }
        let request = self.credentials.present(&presented.evidence)?;
        let selected = boxed_worker::candidate(&self.root, request.binding()).ok()??;
        let target = provider_target(&self.registry.lock().ok()?.config, &selected)?;
        Some(Admission {
            request,
            selected,
            target,
        })
    }

    fn current(&self) -> bool {
        registry_current(&self.root, &self.data, &self.registry)
    }
}

fn registry_current(root: &Path, data: &InputOwner, registry: &Mutex<Registry>) -> bool {
    data.check(root).is_ok()
        && selected_url().is_ok_and(|url| {
            registry.lock().is_ok_and(|registry| {
                registry.key.current() && registry.config.current(url.as_deref())
            })
        })
}

impl<'a> Scope<'a> {
    fn new(runtime: &'a Runtime, presented: &'a Presented, admission: Admission) -> Self {
        Self {
            runtime,
            presented,
            admission,
            deadline: Instant::now() + DEADLINE,
        }
    }

    fn current(&self) -> bool {
        let Admission {
            request, selected, ..
        } = &self.admission;
        request.current_borrowed(
            || {
                let found =
                    boxed_worker::candidate(&self.runtime.root, request.binding()).ok()??;
                (found == *selected).then_some(selected.binding())
            },
            &self.presented.evidence,
            || self.runtime.current(),
        )
    }

    fn observe<T>(&self, read: impl FnOnce(&Pane) -> T) -> Option<(LiveBoxedProvider, T)> {
        self.runtime
            .observer
            .read_during_observation(
                &self.admission.target,
                self.deadline,
                &CancellationToken::default(),
                || self.current(),
                read,
            )
            .ok()
    }

    fn same_live_provider(&self, original: &LiveBoxedProvider) -> bool {
        self.observe(|_| ())
            .is_some_and(|(live, ())| &live == original)
            && self.current()
            && Instant::now() <= self.deadline
    }

    fn caller(&self, pane: &Pane) -> Option<employee::Caller> {
        employee_caller(self.admission.request.binding(), pane.pid)
    }

    fn read(&self, route: Route) -> Reply {
        let root = &self.runtime.root;
        let result = self.observe(|pane| {
            self.caller(pane).map_or_else(
                || journal::Read::Ready(denied()),
                |caller| route.read(root, &caller),
            )
        });
        let Some((_, result)) = result else {
            return self.disconnected();
        };
        let reply = result.finish(root);
        if self.current() { reply } else { denied() }
    }

    fn disconnected(&self) -> Reply {
        if self.current() {
            reconnecting()
        } else {
            denied()
        }
    }
}

fn selected_url() -> Result<Option<String>, std::env::VarError> {
    match std::env::var("REVERIE_API_URL") {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error),
    }
}

fn employee_caller(
    binding: &reverie_contracts::docker_worker_credential::WorkerBinding,
    pane_pid: i32,
) -> Option<employee::Caller> {
    let id = &binding.session_id;
    let request = employee::Request {
        session: Some(id),
        parent: Some(id),
        owner: None,
        service_present: false,
        workspace: employee::Workspace::Shared,
    };
    let terminal = employee::Session {
        id,
        owner: None,
        pid: Some(f64::from(pane_pid)),
        exited: false,
    };
    let seat = employee::Employee {
        id: &binding.employee_id,
        session: id,
        owner: None,
        stopped: false,
        vacation: false,
        migrating: false,
    };
    request
        .admit(terminal, std::iter::once(seat))
        .map(|(_, caller)| caller)
}

fn provider_target(
    config: &BoxedConfiguration,
    selected: &boxed_worker::Candidate,
) -> Option<BoxedProviderTarget> {
    BoxedProviderTarget::new(
        selected.binding(),
        selected.image().clone(),
        &config.configuration().deployment()?,
        selected.probe()?,
        selected.home()?.clone(),
    )
    .ok()
}

struct Presented {
    host: Authority,
    evidence: RequestEvidence,
}

impl Presented {
    fn read(request: &HeaderMap) -> Option<Self> {
        Self::read_with(request, None)
    }

    fn read_with(request: &HeaderMap, additional: Option<&str>) -> Option<Self> {
        if request.contains_key(header::COOKIE)
            || request.contains_key(header::ORIGIN)
            || request.contains_key(header::UPGRADE)
            || request.keys().any(|name| {
                (headers::mixed_identity(name)
                    && !matches!(name.as_str(), IDENTITY | PARENT)
                    && additional != Some(name.as_str()))
                    || name.as_str().starts_with("sec-fetch-")
            })
        {
            return None;
        }
        let host = headers::single(request, "host")
            .ok()??
            .parse::<Authority>()
            .ok()?;
        if host.as_str().contains('@') {
            return None;
        }
        let identity = headers::single(request, IDENTITY).ok()??;
        let parent = headers::single(request, PARENT).ok()??;
        if !(1..=4096).contains(&identity.len()) || parent.len() != 36 {
            return None;
        }
        let evidence = RequestEvidence {
            headers: vec![
                (IDENTITY.into(), Some(identity.into())),
                (PARENT.into(), Some(parent.into())),
            ],
            browser: false,
            key_current: true,
        };
        Some(Self { host, evidence })
    }

    fn at_office(&self, scheme: &str, config: &BoxedConfiguration) -> bool {
        config.configuration().office_url().is_some_and(|url| {
            url.scheme() == scheme
                && url
                    .host_str()
                    .is_some_and(|host| host.eq_ignore_ascii_case(self.host.host()))
                && url.port_or_known_default()
                    == self
                        .host
                        .port_u16()
                        .or(Some(if scheme == "https" { 443 } else { 80 }))
        })
    }
}

impl Drop for Presented {
    fn drop(&mut self) {
        for (_, value) in &mut self.evidence.headers {
            value.zeroize();
        }
    }
}

fn denied() -> Reply {
    json_reply(
        403,
        &json!({"success":false,"error":"journal unavailable for this caller","errorCode":"JOURNAL_UNAVAILABLE"}),
    )
}

fn unavailable() -> Reply {
    json_reply(
        503,
        &json!({"success":false,"error":"journal unavailable","errorCode":"JOURNAL_UNAVAILABLE"}),
    )
}

fn reconnecting() -> Reply {
    let mut reply = response_with_body(
        503,
        "text/plain; charset=utf-8",
        Full::new(Bytes::from_static(RESTORING.as_bytes())).boxed_unsync(),
    );
    reply
        .headers_mut()
        .insert(header::RETRY_AFTER, header::HeaderValue::from_static("5"));
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_headers_reject_other_proofs_and_repeated_identity() {
        let mut headers = HeaderMap::new();
        headers.insert("host", "office:3000".parse().unwrap());
        headers.insert(
            PARENT,
            "22222222-2222-4222-8222-222222222222".parse().unwrap(),
        );
        headers.insert(IDENTITY, "credential".parse().unwrap());
        assert!(Presented::read(&headers).is_some());
        for name in [
            "authorization",
            "cookie",
            "origin",
            "x-reverie-hook-secret",
            "x-reverie-recovery-assertion",
            "sec-fetch-site",
        ] {
            headers.insert(name, "mixed".parse().unwrap());
            assert!(Presented::read(&headers).is_none(), "accepted {name}");
            headers.remove(name);
        }
        headers.append(IDENTITY, "credential".parse().unwrap());
        assert!(Presented::read(&headers).is_none());
    }
}
