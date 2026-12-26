//! The console admits the caller and observes the live layout. The front
//! serves the public reply from the console's private outcome.
use super::{ConsoleSender, RelayBody, forward, framed_json, unavailable};
use http_body_util::{BodyExt, Limited};
use hyper::{Method, Request, Response, StatusCode, body::Incoming, header};
pub(super) use reverie_contracts::tab_layout_api::SELECTION;
use reverie_contracts::tab_layout_api::{ORDER_PATH, Outcome, PATH, PROJECT};

// Legacy stored layouts can be larger than a browser edit. Keep the same
// private response bound used by the live session-read bridge.
const MAX_REPLY: usize = 128 * 1024 * 1024;

pub(super) fn requested(method: &Method, path: &str) -> bool {
    (path == PATH && matches!(*method, Method::GET | Method::PUT))
        || (path == ORDER_PATH && *method == Method::PUT)
}

pub(super) async fn serve(
    console: ConsoleSender,
    mut request: Request<Incoming>,
) -> Response<RelayBody> {
    request.headers_mut().remove(header::ACCEPT_ENCODING);
    request
        .headers_mut()
        .insert(SELECTION, header::HeaderValue::from_static(PROJECT));
    finish(forward(&console, request, None, false).await).await
}

async fn finish(mut response: Response<RelayBody>) -> Response<RelayBody> {
    let Some(marker) = response.headers_mut().remove(SELECTION) else {
        // Authentication, transport errors and legacy replies already carry
        // their complete public response.
        return response;
    };
    let Some(outcome) = marker.to_str().ok().and_then(Outcome::parse) else {
        return unavailable();
    };
    if response.status() != StatusCode::OK {
        return unavailable();
    }
    let (mut parts, payload) = response.into_parts();
    let Ok(payload) = Limited::new(payload, MAX_REPLY).collect().await else {
        return unavailable();
    };
    let payload = payload.to_bytes();
    let Ok(Some(reply)) =
        tokio::task::spawn_blocking(move || outcome.reply(std::str::from_utf8(&payload).ok()?))
            .await
    else {
        return unavailable();
    };
    let Ok(status) = StatusCode::from_u16(reply.status) else {
        return unavailable();
    };
    parts.status = status;
    framed_json(parts, reply.body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;
    use hyper::body::Bytes;

    fn inner(
        status: StatusCode,
        marker: Option<&'static str>,
        body: &'static str,
    ) -> Response<RelayBody> {
        let mut response = Response::new(
            Full::new(Bytes::from_static(body.as_bytes()))
                .map_err(|never| match never {})
                .boxed_unsync(),
        );
        *response.status_mut() = status;
        if let Some(value) = marker {
            response
                .headers_mut()
                .insert(SELECTION, header::HeaderValue::from_static(value));
        }
        response
    }

    #[tokio::test]
    async fn frames_the_admitted_layout_and_conflict_without_exposing_the_relay_header() {
        for (marker, status) in [
            ("layout", StatusCode::OK),
            ("conflict", StatusCode::CONFLICT),
        ] {
            let response = finish(inner(StatusCode::OK, Some(marker), r#"{"version":4}"#)).await;
            assert_eq!(response.status(), status);
            assert!(!response.headers().contains_key(SELECTION));
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(data["data"]["layout"]["version"], 4);
        }
    }

    #[tokio::test]
    async fn admission_refusals_pass_through_and_invalid_private_replies_fail_closed() {
        let denied = finish(inner(
            StatusCode::UNAUTHORIZED,
            None,
            r#"{"success":false}"#,
        ))
        .await;
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        let malformed = finish(inner(StatusCode::OK, Some("layout"), r#""not a layout""#)).await;
        assert_eq!(malformed.status(), StatusCode::BAD_GATEWAY);
        assert!(!malformed.headers().contains_key(SELECTION));
        let wrong_status = finish(inner(StatusCode::FORBIDDEN, Some("layout"), "{}")).await;
        assert_eq!(wrong_status.status(), StatusCode::BAD_GATEWAY);
    }
}
