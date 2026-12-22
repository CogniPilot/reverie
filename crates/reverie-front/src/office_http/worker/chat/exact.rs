//! One-use exact-read receipts for the live boxed session.
mod notice;

use super::{chat_path, denied, path_id, presentation, unavailable};
use crate::{
    office_http::{
        Reply, json_reply, read_json_body, response,
        worker::{Presented, Scope, Workers},
    },
    owner_identity::now_ms,
};
use hyper::{Method, Request, Uri, body::Incoming};
use reverie_contracts::chat_notice::{RESOLVE_TAIL, ResolveRequest};
use reverie_core::chat_read::{Binding, Pid, ReadUse, Receipt, Receipts, Scope as ReadScope};
use reverie_host::engine_metadata::LiveBoxedProvider;
use reverie_store::chat_database::office_rooms::{
    AgentExactMessage, agent_exact_message, new_exact_read_token,
};
use serde::Deserialize;
use serde_json::json;
use std::time::Instant;

pub(in crate::office_http) enum Route {
    Read(Target),
    Acknowledge(Target),
    ResolveNotice,
    SetPhoneMode,
    Invalid,
}

pub(in crate::office_http) struct Target {
    room: String,
    message: String,
}

impl Route {
    pub(in crate::office_http) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        let path = chat_path(uri.path())?;
        if *method == Method::POST && path == RESOLVE_TAIL {
            return Some(Self::ResolveNotice);
        }
        if *method == Method::POST && path == "/alert-mode" {
            return Some(Self::SetPhoneMode);
        }
        let (room, tail) = path.strip_prefix('/')?.split_once("/messages/")?;
        let message = match *method {
            Method::GET if !tail.contains('/') => tail,
            Method::POST => tail.strip_suffix("/read-ack")?,
            _ => return None,
        };
        let (Some(room), Some(message)) = (path_id(room, 100), path_id(message, 200)) else {
            return Some(Self::Invalid);
        };
        let target = Target { room, message };
        Some(if *method == Method::GET {
            Self::Read(target)
        } else {
            Self::Acknowledge(target)
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input {
    read_token: String,
}

enum Write {
    Acknowledge(Target, String),
    Resolve(ResolveRequest),
    Phone(super::phone::Input),
}

impl Write {
    fn decode(route: Route, bytes: &[u8]) -> Option<Self> {
        match route {
            Route::Acknowledge(target) => {
                let Input { read_token } = serde_json::from_slice(bytes).ok()?;
                (1..=100)
                    .contains(&read_token.encode_utf16().count())
                    .then_some(Self::Acknowledge(target, read_token))
            }
            Route::ResolveNotice => notice::decode(bytes).map(Self::Resolve),
            Route::SetPhoneMode => super::phone::Input::decode(bytes).map(Self::Phone),
            _ => None,
        }
    }

    fn apply(self, scope: &Scope<'_>) -> Result<Reply, Failure> {
        match self {
            Self::Acknowledge(target, token) => scope.acknowledge(&target, &token),
            Self::Resolve(request) => scope.resolve_notice(request),
            Self::Phone(request) => Ok(scope.set_phone_mode(request)),
        }
    }
}

pub(in crate::office_http::worker) struct ExactReads {
    clock: Instant,
    receipts: Receipts<Instance>,
}

#[derive(Eq, PartialEq)]
struct Instance {
    provider: LiveBoxedProvider,
    credential: String,
    generation: u64,
}

impl Default for ExactReads {
    fn default() -> Self {
        Self {
            clock: Instant::now(),
            receipts: Receipts::default(),
        }
    }
}

impl ExactReads {
    fn millis(&self) -> f64 {
        self.clock.elapsed().as_secs_f64() * 1000.
    }

    fn issue(
        &mut self,
        token: String,
        key: ReadScope,
        binding: Binding<Instance>,
        revision: [u8; 32],
    ) -> bool {
        let now = self.millis();
        self.receipts.expire(now).for_each(drop);
        self.receipts
            .insert(token, || {
                Ok::<_, std::convert::Infallible>(Receipt::new(key, binding, revision, now))
            })
            .unwrap_or(false)
    }

    fn begin(
        &mut self,
        token: &str,
        key: &ReadScope,
        observed: &Binding<Instance>,
        revision: [u8; 32],
    ) -> bool {
        self.verify(token, key, observed, revision, ReadUse::BeginAck)
            && self.receipts.begin_ack(token)
    }

    fn verify(
        &self,
        token: &str,
        key: &ReadScope,
        observed: &Binding<Instance>,
        revision: [u8; 32],
        purpose: ReadUse,
    ) -> bool {
        let now = self.millis();
        self.receipts
            .get(token, key, now, purpose)
            .is_some_and(|receipt| {
                let expected = &receipt.binding;
                receipt.same_version(revision, now)
                    && expected.employee == observed.employee
                    && expected.pid == observed.pid
                    && expected.instance == observed.instance
            })
    }

    fn live_ack(&self, token: &str, key: &ReadScope, revision: [u8; 32]) -> bool {
        let now = self.millis();
        self.receipts
            .get(token, key, now, ReadUse::FinishAck)
            .is_some_and(|receipt| receipt.same_version(revision, now))
    }
}

#[derive(Clone, Copy)]
enum Failure {
    Denied,
    Busy,
    Missing,
    Invalid,
    Disconnected,
    Changed,
}

impl Failure {
    fn reply(self) -> Reply {
        match self {
            Self::Denied => denied(),
            Self::Busy => unavailable(),
            Self::Missing => problem(404, "NOT_FOUND", "No visible chat message"),
            Self::Invalid => problem(400, "INVALID_INPUT", "Invalid exact-read request"),
            Self::Disconnected => super::super::reconnecting(),
            Self::Changed => problem(
                409,
                "CONFLICT",
                "Exact-read receipt or message changed; read it again",
            ),
        }
    }
}

impl Workers {
    pub(in crate::office_http) async fn exact_chat(
        &self,
        route: Route,
        request: Request<Incoming>,
        scheme: &'static str,
    ) -> Reply {
        if let Route::Read(target) = route {
            return self.exact_get(target, request, scheme).await;
        }
        if matches!(route, Route::Invalid) {
            return Failure::Invalid.reply();
        }
        let (presented, admission) = match self.admit_write(request.headers(), scheme).await {
            Ok(admitted) => admitted,
            Err(reason) => return reason.reply(),
        };
        let phone = matches!(route, Route::SetPhoneMode);
        let invalid = || {
            if phone {
                problem(
                    400,
                    "INVALID_INPUT",
                    "Expected ring, vibrate or silent and a duration greater than zero and at most eight hours",
                )
            } else {
                Failure::Invalid.reply()
            }
        };
        if request.uri().query().is_some_and(|query| !query.is_empty()) {
            return invalid();
        }
        let bytes = match read_json_body(request, 4096).await {
            Ok(bytes) => bytes,
            Err(problem) => return problem.reply(),
        };
        let Some(write) = Write::decode(route, &bytes) else {
            return invalid();
        };
        self.dispatch(move |runtime| {
            write
                .apply(&Scope::new(runtime, &presented, admission))
                .unwrap_or_else(Failure::reply)
        })
        .await
    }

    async fn exact_get(
        &self,
        target: Target,
        request: Request<Incoming>,
        scheme: &'static str,
    ) -> Reply {
        let Some(presented) = Presented::read(request.headers()) else {
            return denied();
        };
        self.dispatch(move |runtime| {
            let Some(admission) = runtime.admit(scheme, &presented) else {
                return denied();
            };
            Scope::new(runtime, &presented, admission)
                .exact_read(&target)
                .unwrap_or_else(Failure::reply)
        })
        .await
    }
}

struct Observed {
    message: AgentExactMessage,
    key: ReadScope,
    binding: Binding<Instance>,
}

impl Scope<'_> {
    fn exact_observation(&self, target: &Target) -> Result<Observed, Failure> {
        let Some((provider, result)) = self.observe(|pane| {
            let actor = self.caller(pane).ok_or(Failure::Denied)?;
            let key = ReadScope {
                session: actor.session().encode_utf16().collect(),
                room: target.room.encode_utf16().collect(),
                message: target.message.encode_utf16().collect(),
            };
            let employee = actor.employee().encode_utf16().collect();
            let message =
                agent_exact_message(&self.runtime.root, actor, &target.room, &target.message)
                    .map_err(|_| Failure::Busy)?
                    .ok_or(Failure::Missing)?;
            Ok((key, employee, message))
        }) else {
            return Err(if self.current() {
                Failure::Disconnected
            } else {
                Failure::Denied
            });
        };
        if !self.current() {
            return Err(Failure::Denied);
        }
        let (key, employee, message) = result?;
        let worker = self.admission.request.binding();
        let binding = Binding {
            employee: Some(employee),
            pid: Pid::Running(f64::from(provider.pane.pid)),
            instance: Instance {
                provider,
                credential: worker.credential_id.clone(),
                generation: worker.session_generation,
            },
        };
        Ok(Observed {
            message,
            key,
            binding,
        })
    }

    fn exact_read(&self, target: &Target) -> Result<Reply, Failure> {
        let Observed {
            message,
            key,
            binding,
            ..
        } = self.exact_observation(target)?;
        let token = new_exact_read_token().map_err(|_| Failure::Busy)?;
        let payload = message
            .finish(&self.runtime.root, &token, presentation())
            .map_err(|_| Failure::Busy)?
            .ok_or(Failure::Changed)?;
        if !self.current() {
            return Err(Failure::Denied);
        }
        if !self
            .runtime
            .exact_reads
            .borrow_mut()
            .issue(token, key, binding, message.revision())
        {
            return Err(Failure::Busy);
        }
        Ok(response(
            200,
            format!(r#"{{"success":true,"data":{payload}}}"#),
        ))
    }

    fn acknowledge(&self, target: &Target, token: &str) -> Result<Reply, Failure> {
        let Observed {
            message,
            key,
            binding,
        } = self.exact_observation(target)?;
        let revision = message.revision();
        if !self
            .runtime
            .exact_reads
            .borrow_mut()
            .begin(token, &key, &binding, revision)
        {
            return Err(Failure::Changed);
        }
        let result = message.acknowledge(&self.runtime.root, now_ms(), || {
            self.same_live_provider(&binding.instance.provider)
                && self
                    .runtime
                    .exact_reads
                    .borrow()
                    .live_ack(token, &key, revision)
        });
        self.runtime
            .exact_reads
            .borrow_mut()
            .receipts
            .finish_ack(token);
        match result {
            Ok(true) => Ok(json_reply(
                200,
                &json!({"success":true,"data":{"acknowledged":target.message}}),
            )),
            Ok(false) => Err(Failure::Changed),
            Err(_) => Err(Failure::Busy),
        }
    }
}

fn problem(status: u16, code: &str, error: &str) -> Reply {
    json_reply(
        status,
        &json!({"success":false,"errorCode":code,"error":error}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(method: Method, path: &str) -> Option<Route> {
        Route::at(&method, &path.parse().unwrap())
    }

    #[test]
    fn exact_routes_do_not_intercept_pages_or_message_actions() {
        let result = route(
            Method::GET,
            "/api/v1/chatrooms/synthetic%2Droom/messages/earlier",
        );
        assert!(
            matches!(result, Some(Route::Read(target)) if target.room == "synthetic-room" && target.message == "earlier")
        );
        assert!(matches!(
            route(
                Method::POST,
                "/api/chatrooms/room/messages/earlier/read-ack"
            ),
            Some(Route::Acknowledge(_))
        ));
        assert!(matches!(
            route(Method::GET, "/api/chatrooms/room/messages/nested%2Fother"),
            Some(Route::Invalid)
        ));
        assert!(route(Method::GET, "/api/chatrooms/room/messages").is_none());
        assert!(
            route(
                Method::POST,
                "/api/chatrooms/room/messages/earlier/image-paths"
            )
            .is_none()
        );
    }
}
