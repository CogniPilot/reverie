//! Bind a Plans response to the current worker and its fresh view grant.
use super::{Admission, Presented, Reply, Scope, Workers, denied};
use hyper::HeaderMap;
use reverie_store::plan_allocations::worker_may_view_all;

pub(in crate::office_http) struct QuotaProof(Presented, Admission);

impl Workers {
    pub(in crate::office_http) async fn quota_proof(
        &self,
        headers: &HeaderMap,
        scheme: &'static str,
    ) -> Result<QuotaProof, Reply> {
        self.admit_write(headers, scheme)
            .await
            .map(|(presented, admitted)| QuotaProof(presented, admitted))
            .map_err(super::Preflight::reply)
    }

    pub(in crate::office_http) async fn quota_response(
        &self,
        proof: QuotaProof,
        render: impl FnOnce(&str, bool) -> Reply + Send + 'static,
    ) -> Reply {
        self.dispatch(move |runtime| {
            let QuotaProof(presented, admitted) = proof;
            let scope = Scope::new(runtime, &presented, admitted);
            let Some((original, Some(caller))) = scope.observe(|pane| scope.caller(pane)) else {
                return scope.disconnected();
            };
            let allow_all =
                || worker_may_view_all(&runtime.root, caller.employee(), caller.session());
            let broad = allow_all();
            let response = render(caller.session(), broad);
            if scope.same_live_provider(&original) && (!broad || allow_all()) {
                response
            } else {
                denied()
            }
        })
        .await
    }
}
