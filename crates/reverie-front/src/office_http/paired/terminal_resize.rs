//! The console authorizes the browser command. Only the Rust view changes its PTY.
use super::{RelayBody, matches};
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Method, Response, StatusCode, body::Bytes, header};
use reverie_application::office_terminals::OfficeTerminals;
use reverie_contracts::terminal_lane_v1::{
    AttachmentReply, AttachmentViewport, Refusal, RequestId,
};
use serde::Deserialize;
use serde_json::json;

pub(super) const SELECT_RESIZE: &str = "x-reverie-terminal-resize";

pub(super) fn requested(method: &Method, path: &str) -> bool {
    method == Method::POST && matches("/api/sessions/*/resize", path)
}

pub(super) fn prepare(headers: &mut HeaderMap) {
    headers.insert(SELECT_RESIZE, header::HeaderValue::from_static("1"));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resizing {
    handle: RequestId,
    view: RequestId,
    cols: u16,
    rows: u16,
    viewport: AttachmentViewport,
    force: bool,
}

pub(super) async fn finish(
    terminals: OfficeTerminals,
    mut response: Response<RelayBody>,
) -> Response<RelayBody> {
    let selection = response.headers_mut().remove(SELECT_RESIZE);
    let Some(selection) = selection.filter(|_| response.status().is_success()) else {
        return response;
    };
    let (status, value) = match apply(terminals, selection.as_bytes()).await {
        Ok((cols, rows)) => (
            StatusCode::OK,
            json!({"success": true, "data": {"cols": cols, "rows": rows}}),
        ),
        Err(refusal) => (
            StatusCode::from_u16(refusal.status()).unwrap_or(StatusCode::SERVICE_UNAVAILABLE),
            json!({"success": false, "error": refusal.error()}),
        ),
    };
    let (mut parts, _) = response.into_parts();
    parts.status = status;
    for name in [
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::ETAG,
        header::CONTENT_ENCODING,
    ] {
        parts.headers.remove(name);
    }
    let body = Full::new(Bytes::from(value.to_string()))
        .map_err(|never| match never {})
        .boxed_unsync();
    Response::from_parts(parts, body)
}

pub(super) fn apply(
    terminals: OfficeTerminals,
    request: &[u8],
) -> impl Future<Output = Result<(u16, u16), Refusal>> + use<> {
    let selection = serde_json::from_slice::<Resizing>(request).map_err(|_| Refusal::INVALID);
    async move {
        let selected = selection?;
        match terminals
            .resize_view(
                selected.view,
                selected.handle,
                selected.cols,
                selected.rows,
                selected.viewport,
                selected.force,
            )
            .await?
        {
            AttachmentReply::Sized { cols, rows } => Ok((cols, rows)),
            _ => Err(Refusal::UNAVAILABLE),
        }
    }
}
