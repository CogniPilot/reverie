//! Send one attachment, whole or as the byte range a media element asks for.
use super::{
    super::{NOT_FOUND, Office, Problem, Reply, RoomId, UNAVAILABLE, live_session, refusal},
    READERS, SANDBOX, TRANSFER_LIFETIME, primary_owner,
    range::{self, ByteRange},
};
use crate::{
    office_http::{FRONT_TIMEOUT, ReplyBody, response_with_body},
    owner_identity::CurrentStatus,
};
use http_body_util::BodyExt;
use hyper::{
    HeaderMap,
    body::{Body, Bytes, Frame, SizeHint},
    header::{self, HeaderValue},
};
use reverie_store::{
    chat_database::office_rooms::{self, Audience},
    chat_files::{Opened, Served},
};
use std::{
    convert::Infallible,
    fs::File,
    io::{Read, Seek, SeekFrom},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{sync::mpsc, task::spawn_blocking, time::timeout};

const CHUNK: usize = 64 * 1024;

fn no_such_file() -> Reply {
    refusal(404, "NOT_FOUND", "No such file")
}

/// `encodeURIComponent`, as the console names the file in `Content-Disposition`.
fn uri_component(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

impl Office {
    pub(super) async fn download(
        &self,
        room: Option<RoomId>,
        file: Option<String>,
        browser: CurrentStatus,
        headers: &HeaderMap,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        if !primary_owner(&browser) {
            return Err(READERS);
        }
        let room = room.ok_or(NOT_FOUND)?.0;
        let Some(file) = file else {
            return Ok(no_such_file());
        };
        let scope = room.clone();
        let references = self
            .reader
            .read_from(move |root| {
                office_rooms::attachment_references(root, &scope, Audience::PrimaryOwner)
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| UNAVAILABLE)?
            .ok_or(NOT_FOUND)?;
        drop(live_session(&self.sessions, &browser).await?);
        // A file whose only reference is a deleted message is not served; a restore serves it again.
        if !references.serves(&file) {
            return Ok(no_such_file());
        }
        let files = self.chat_files.clone();
        let opened = timeout(
            FRONT_TIMEOUT,
            spawn_blocking(move || files.open(&room, &file)),
        )
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?;
        match opened {
            Opened::File(served) => {
                let mut ranges = headers.get_all(header::RANGE).iter();
                let requested = match (ranges.next(), ranges.next()) {
                    (Some(only), None) => only.to_str().ok(),
                    _ => None,
                };
                // The transfer outlives an ordinary request, and the connection ends with it.
                let _ = long_response.try_send(TRANSFER_LIFETIME);
                send(served, requested)
            }
            Opened::Missing => Ok(no_such_file()),
            Opened::Blocked(blocked) => Ok(refusal(403, "FORBIDDEN", &blocked.error)),
        }
    }
}

/// The reply for an open file: `200` with all of it, `206` with one range, or `416`.
fn send(served: Served, requested: Option<&str>) -> Result<Reply, Problem> {
    let size = served.size;
    let (status, span) = match range::parse(requested, size) {
        ByteRange::Full => (200, Some((0, size))),
        ByteRange::Partial { start, end } => (206, Some((start, end - start + 1))),
        ByteRange::Unsatisfiable => (416, None),
    };
    let content_range = match (status, span) {
        (206, Some((start, length))) => {
            Some(format!("bytes {start}-{}/{size}", start + length - 1))
        }
        (416, _) => Some(format!("bytes */{size}")),
        _ => None,
    };
    let (start, length) = span.unwrap_or_default();
    let kind = served.inline.unwrap_or("application/octet-stream");
    let disposition = format!(
        "{}; filename*=UTF-8''{}",
        if served.inline.is_some() {
            "inline"
        } else {
            "attachment"
        },
        uri_component(&served.name)
    );
    // A linked file is read live from the shared drive; an upload never changes.
    let cache = if served.linked {
        "no-store"
    } else {
        "private, max-age=86400"
    };
    let mut reply = response_with_body(status, kind, file_body(served.file, start, length));
    let headers = reply.headers_mut();
    let value = |text: String| HeaderValue::from_str(&text).map_err(|_| UNAVAILABLE);
    headers.insert(header::CONTENT_DISPOSITION, value(disposition)?);
    headers.insert(header::CONTENT_SECURITY_POLICY, SANDBOX);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    headers.insert(header::CONTENT_LENGTH, length.into());
    if let Some(range) = content_range {
        headers.insert(header::CONTENT_RANGE, value(range)?);
    }
    Ok(reply)
}

/// The next piece of a file with `left` bytes still to send. A file that ends early ends the body short of
/// its length, which the client sees.
fn next_chunk(file: &mut File, left: u64) -> Option<Bytes> {
    let mut chunk = vec![0; CHUNK.min(usize::try_from(left).unwrap_or(CHUNK))];
    let read = file.read(&mut chunk).ok().filter(|read| *read > 0)?;
    chunk.truncate(read);
    Some(Bytes::from(chunk))
}

/// Read the range and hand it over piece by piece, until it is sent or the client has gone.
fn pump(mut file: File, start: u64, length: u64, send: &mpsc::Sender<Bytes>) {
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    let mut left = length;
    while let Some(chunk) = next_chunk(&mut file, left) {
        left -= chunk.len() as u64;
        if send.blocking_send(chunk).is_err() {
            return;
        }
    }
}

/// `length` bytes of the file from `start`, read off the async threads as the client takes them.
fn file_body(file: File, start: u64, length: u64) -> ReplyBody {
    let (send, chunks) = mpsc::channel(2);
    if length > 0 {
        spawn_blocking(move || pump(file, start, length, &send));
    }
    FileBody {
        chunks,
        left: length,
    }
    .boxed_unsync()
}

struct FileBody {
    chunks: mpsc::Receiver<Bytes>,
    left: u64,
}

impl Body for FileBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.chunks.poll_recv(context).map(|chunk| {
            chunk.map(|bytes| {
                self.left = self.left.saturating_sub(bytes.len() as u64);
                Ok(Frame::data(bytes))
            })
        })
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}

#[cfg(test)]
mod tests {
    use super::uri_component;

    #[test]
    fn file_names_are_encoded_as_the_console_encodes_them() {
        assert_eq!(
            uri_component("plan v2_(final).pdf"),
            "plan%20v2_(final).pdf"
        );
        assert_eq!(
            uri_component("été 日本.png"),
            "%C3%A9t%C3%A9%20%E6%97%A5%E6%9C%AC.png"
        );
        assert_eq!(uri_component("a-b~c!d*e'f"), "a-b~c!d*e'f");
    }
}
