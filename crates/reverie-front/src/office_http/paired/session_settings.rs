//! The console admits the caller and applies live effects. Rust owns the public reply.
use super::{ConsoleSender, RelayBody, forward, framed_json, unavailable};
use http_body_util::{BodyExt, Limited};
use hyper::{Request, Response, StatusCode, body::Incoming, header};
pub(super) use reverie_contracts::session_settings_api::SELECTION;
use reverie_contracts::session_settings_api::{PROJECT, Setting};

const MAX_REPLY: usize = 128 * 1024;

pub(super) async fn serve(
    console: ConsoleSender,
    mut request: Request<Incoming>,
    setting: Setting,
) -> Response<RelayBody> {
    request.headers_mut().remove(header::ACCEPT_ENCODING);
    request
        .headers_mut()
        .insert(SELECTION, header::HeaderValue::from_static(PROJECT));
    finish(setting, forward(&console, request, None, false).await).await
}

async fn finish(setting: Setting, mut response: Response<RelayBody>) -> Response<RelayBody> {
    let Some(marker) = response.headers_mut().remove(SELECTION) else {
        return response;
    };
    if response.status() != StatusCode::OK {
        return unavailable();
    }
    let (mut parts, body) = response.into_parts();
    let Ok(body) = Limited::new(body, MAX_REPLY).collect().await else {
        return unavailable();
    };
    let body = body.to_bytes();
    let reply = marker
        .to_str()
        .ok()
        .zip(std::str::from_utf8(&body).ok())
        .and_then(|(outcome, payload)| setting.reply(outcome, payload, true));
    let Some(reply) = reply else {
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
        if let Some(marker) = marker {
            response
                .headers_mut()
                .insert(SELECTION, header::HeaderValue::from_static(marker));
        }
        response
    }

    #[tokio::test]
    async fn serves_the_admitted_outcome_without_private_headers() {
        let response = finish(
            Setting::Color,
            inner(StatusCode::OK, Some("invalid-color"), "null"),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(!response.headers().contains_key(SELECTION));
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            br#"{"success":false,"error":"Invalid color","errorCode":"INVALID_INPUT"}"#.as_slice(),
        );
    }

    #[tokio::test]
    async fn leaves_an_admission_refusal_intact_and_rejects_a_mismatched_projection() {
        let response = finish(Setting::Name, inner(StatusCode::NOT_FOUND, None, "{}")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let response = finish(
            Setting::Name,
            inner(StatusCode::OK, Some("missing-pin"), r#""id""#),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert!(!response.headers().contains_key(SELECTION));
    }
}
