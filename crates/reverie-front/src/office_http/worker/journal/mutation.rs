//! Admit worker journal mutations before reading a bounded request body.
use super::{
    super::{Scope, Workers, denied, unavailable},
    invalid,
};
use crate::{
    office_http::{Reply, read_json_body, response},
    owner_identity::now_ms,
};
use hyper::{Method, Request, Uri, body::Incoming};
use reverie_store::employee_journal::{AgentJournalWrite, JournalWriteKind};

pub(in crate::office_http) struct WriteRoute(JournalWriteKind);

impl WriteRoute {
    pub(in crate::office_http) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if *method != Method::POST {
            return None;
        }
        match uri.path() {
            "/api/agent/journal/save" => Some(Self(JournalWriteKind::Save)),
            "/api/agent/journal/import" => Some(Self(JournalWriteKind::Import)),
            _ => None,
        }
    }

    fn body_limit(&self) -> usize {
        match self.0 {
            JournalWriteKind::Save => 16 * 1024,
            JournalWriteKind::Import => 128 * 1024,
        }
    }
}

impl Workers {
    pub(in crate::office_http) async fn write(
        &self,
        route: WriteRoute,
        request: Request<Incoming>,
        scheme: &'static str,
    ) -> Reply {
        let (presented, admission) = match self.admit_write(request.headers(), scheme).await {
            Ok(proof) => proof,
            Err(reason) => return reason.reply(),
        };
        if request.uri().query().is_some_and(|query| !query.is_empty()) {
            return invalid();
        }
        let body = match read_json_body(request, route.body_limit()).await {
            Ok(body) => body,
            Err(problem) => return problem.reply(),
        };
        let Ok(wire) = std::str::from_utf8(&body) else {
            return invalid();
        };
        let write = match route.0.decode(wire) {
            Ok(write) => write,
            Err(refusal) => {
                return refusal.agent_reply().map_or_else(
                    |_| unavailable(),
                    |reply| response(reply.status, reply.body),
                );
            }
        };
        self.dispatch(move |runtime| Scope::new(runtime, &presented, admission).write(write))
            .await
    }
}

impl Scope<'_> {
    fn write(&self, write: AgentJournalWrite) -> Reply {
        let Some((before, ())) = self.observe(|_| ()) else {
            return self.disconnected();
        };
        let Some(actor) = self.caller(&before.pane) else {
            return denied();
        };
        let now = now_ms().try_into().unwrap_or(i64::MAX);
        let reply = write.apply(&self.runtime.root, &actor, now, || {
            self.same_live_provider(&before)
        });
        match reply {
            Ok(reply) => response(reply.status, reply.body),
            Err(_) if self.current() => unavailable(),
            Err(_) => denied(),
        }
    }
}
