//! Boxed Claude can refresh standing rules in its authenticated compaction hook.
use super::{Presented, Reply, Scope, Workers, denied, headers, json_reply, unavailable};
use crate::office_http::{Problem, read_json_body};
use hyper::{HeaderMap, Request, body::Incoming};
use reverie_contracts::{
    boxed_provider::Hooks,
    docker_worker_source::StockProvider,
    office_hook::{COMPACT_FINISHED, GENERATION_HEADER, MAX_CALLBACK_BYTES, SessionStartContext},
};
use reverie_core::provider_hooks::Generation;
use reverie_store::chat_database::office_rooms::RulesObservation;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    event: String,
    session_id: String,
}

impl Workers {
    pub(in crate::office_http) async fn hook(
        &self,
        request: Request<Incoming>,
        scheme: &'static str,
    ) -> Result<Reply, Problem> {
        let Some((presented, generation)) = hook_headers(request.headers()) else {
            return Ok(denied());
        };
        let (presented, admission) = match self.admit_presented(presented, scheme).await {
            Ok(admission) => admission,
            Err(refusal) => return Ok(refusal.reply()),
        };
        let wire = read_json_body(request, MAX_CALLBACK_BYTES).await?;
        let report: Report = serde_json::from_slice(&wire)
            .map_err(|_| Problem::new(400, "Invalid provider report"))?;
        if report.session_id != admission.request.binding().session_id {
            return Ok(denied());
        }
        if report.event != COMPACT_FINISHED {
            return Err(Problem::new(501, "This provider report is unavailable"));
        }
        Ok(self
            .dispatch(move |runtime| {
                Scope::new(runtime, &presented, admission).compact(&generation)
            })
            .await)
    }
}

fn hook_headers(request: &HeaderMap) -> Option<(Presented, Generation)> {
    let generation = headers::single(request, GENERATION_HEADER).ok()??;
    if generation.len() > 256 {
        return None;
    }
    let generation = Generation::parse(generation.to_owned())?;
    Some((
        Presented::read_with(request, Some(GENERATION_HEADER))?,
        generation,
    ))
}

impl Scope<'_> {
    fn compact(&self, generation: &Generation) -> Reply {
        if self.admission.selected.provider() != StockProvider::Claude {
            return denied();
        }
        let observed = self.observe(|pane| {
            let Hooks::Generation(expected) = &pane.hooks else {
                return None;
            };
            if !expected.matches(generation.as_str()) {
                return None;
            }
            let caller = self.caller(pane)?;
            Some(RulesObservation::read(&self.runtime.root, &caller))
        });
        let Some((_, rules)) = observed else {
            return self.disconnected();
        };
        let Some(rules) = rules else {
            return denied();
        };
        let line = rules.and_then(|rules| rules.finish(&self.runtime.root));
        if !self.current() {
            return denied();
        }
        let context = line.map(|line| {
            serde_json::to_string(&SessionStartContext::new(format!(
                "Your context was compacted. {line}"
            )))
        });
        match context.transpose() {
            Ok(context) => json_reply(200, &json!({"success":true,"data":context})),
            Err(_) => unavailable(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_is_required_only_in_the_scoped_hook_lane() {
        let mut request = HeaderMap::new();
        request.insert("host", "office:3000".parse().unwrap());
        request.insert(super::super::IDENTITY, "synthetic".parse().unwrap());
        request.insert(
            super::super::PARENT,
            "22222222-2222-4222-8222-222222222222".parse().unwrap(),
        );
        assert!(Presented::read(&request).is_some());
        assert!(hook_headers(&request).is_none());
        request.insert(GENERATION_HEADER, "launch-1".parse().unwrap());
        assert!(Presented::read(&request).is_none());
        assert!(hook_headers(&request).is_some());
        request.insert("x-reverie-hook-secret", "mixed".parse().unwrap());
        assert!(hook_headers(&request).is_none());
        request.remove("x-reverie-hook-secret");
        request.append(GENERATION_HEADER, "launch-2".parse().unwrap());
        assert!(hook_headers(&request).is_none());
    }
}
