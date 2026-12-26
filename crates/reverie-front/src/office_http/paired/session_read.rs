//! Serve detail reads using the console's scoped live observations.
use super::{RelayBody, matches, unavailable};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{HeaderMap, Method, Response, body::Bytes, header};
use reverie_contracts::session_read::project_detail_response;

pub(super) const OBSERVATIONS: &str = "x-reverie-session-read";
const MAX_BODY: usize = 128 * 1024 * 1024;

pub(super) fn prepare(headers: &mut HeaderMap) {
    headers.remove(header::ACCEPT_ENCODING);
    headers.insert(OBSERVATIONS, header::HeaderValue::from_static("1"));
}

pub(super) fn detail_requested(method: &Method, path: &str) -> bool {
    method == Method::GET && matches("/api/sessions/*", path)
}

pub(super) async fn finish(mut response: Response<RelayBody>) -> Response<RelayBody> {
    let observed = response.headers_mut().remove(OBSERVATIONS);
    // Refusals and legacy console replies are already complete HTTP responses.
    let Some(observed) = observed.filter(|_| response.status().is_success()) else {
        return response;
    };
    if observed != "1" {
        return unavailable();
    }
    let (mut parts, body) = response.into_parts();
    let Ok(body) = Limited::new(body, MAX_BODY).collect().await else {
        return unavailable();
    };
    let body = body.to_bytes();
    let Ok(Some(body)) = tokio::task::spawn_blocking(move || {
        let body = std::str::from_utf8(&body).ok()?;
        project_detail_response(body).map(Bytes::from)
    })
    .await
    else {
        return unavailable();
    };
    for name in [
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::ETAG,
    ] {
        parts.headers.remove(name);
    }
    Response::from_parts(
        parts,
        Full::new(body)
            .map_err(|never| match never {})
            .boxed_unsync(),
    )
}
