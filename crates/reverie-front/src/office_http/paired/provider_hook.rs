//! The console authenticates the callback and applies its session effects.
//! The front publishes the authenticated acknowledgement on the public route.
use super::{ConsoleSender, RelayBody, forward, unavailable};
use crate::office_http::json_reply;
use http_body_util::BodyExt;
use hyper::{Method, Request, Response, StatusCode, body::Incoming, header};
use reverie_contracts::office_hook::{CallbackOutcome, PATH};
use serde_json::json;

pub(super) const OUTCOME: &str = "x-reverie-provider-callback";

pub(super) fn requested(method: &Method, path: &str) -> bool {
    method == Method::POST && path == PATH
}

pub(super) async fn serve(
    console: ConsoleSender,
    mut request: Request<Incoming>,
) -> Response<RelayBody> {
    request
        .headers_mut()
        .insert(OUTCOME, header::HeaderValue::from_static("project"));
    acknowledge(forward(&console, request, None, false).await)
}

fn acknowledge(mut projected: Response<RelayBody>) -> Response<RelayBody> {
    let Some(outcome) = projected.headers_mut().remove(OUTCOME) else {
        return projected;
    };
    if projected.status() != StatusCode::NO_CONTENT {
        return unavailable();
    }
    let Some(outcome) = outcome.to_str().ok().and_then(CallbackOutcome::parse) else {
        return unavailable();
    };
    let data = match outcome {
        CallbackOutcome::Observed => json!({}),
        wake => json!(wake),
    };
    let (mut parts, _) = projected.into_parts();
    parts.status = StatusCode::OK;
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::CONTENT_ENCODING);
    parts.headers.remove(header::TRANSFER_ENCODING);
    parts.headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    let body = json_reply(200, &json!({"success": true, "data": data})).into_body();
    Response::from_parts(parts, body.map_err(|never| match never {}).boxed_unsync())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reports_and_wake_outcomes_have_the_existing_public_shape() {
        for (outcome, data) in [
            ("observed", json!({})),
            ("wake", json!("wake")),
            ("wait", json!("wait")),
            ("covered", json!("covered")),
            ("closed", json!("closed")),
        ] {
            let mut private = json_reply(204, &json!(null))
                .map(|body| body.map_err(|never| match never {}).boxed_unsync());
            private
                .headers_mut()
                .insert(OUTCOME, header::HeaderValue::from_static(outcome));
            let public = acknowledge(private);
            assert_eq!(public.status(), StatusCode::OK);
            assert!(!public.headers().contains_key(OUTCOME));
            let bytes = public.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                json!({"success": true, "data": data})
            );
        }
    }

    #[test]
    fn a_console_refusal_cannot_become_a_successful_report() {
        let denied = json_reply(403, &json!({"success": false}))
            .map(|body| body.map_err(|never| match never {}).boxed_unsync());
        let denied = acknowledge(denied);
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let mut malformed = denied;
        malformed
            .headers_mut()
            .insert(OUTCOME, header::HeaderValue::from_static("observed"));
        let failure = acknowledge(malformed);
        assert_eq!(failure.status(), StatusCode::BAD_GATEWAY);
        assert!(!failure.headers().contains_key(OUTCOME));
    }
}
