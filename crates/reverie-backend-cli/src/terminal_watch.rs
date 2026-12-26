//! Follow an authenticated Office event stream over HTTP/1.
use http::{Request, Response, StatusCode, Uri, header};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper_util::rt::TokioIo;
use reverie_contracts::terminal_api::STREAM_TYPE;
use reverie_http::{BoxStream, http1_builder, platform_tls, send_response};
use reverie_office_cli::{OfficeRequest, ReadError};
use std::time::Duration;
use tokio::{net::TcpStream, time::timeout};

const DEADLINE: Duration = Duration::from_secs(10);
type Result<T> = std::result::Result<T, ReadError>;

pub(super) fn watch(input: OfficeRequest<'_>, output: &mut dyn FnMut(&[u8]) -> bool) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ReadError::Unavailable)?;
    runtime.block_on(async {
        let reply = timeout(DEADLINE, response(input))
            .await
            .map_err(|_| ReadError::Unavailable)??;
        verify(&reply)?;
        receive(reply.into_body(), output).await
    })
}

async fn response(input: OfficeRequest<'_>) -> Result<Response<Incoming>> {
    let uri: Uri = input.url.parse().map_err(|_| ReadError::Unavailable)?;
    let authority = uri.authority().ok_or(ReadError::Unavailable)?;
    let target = uri.path_and_query().ok_or(ReadError::Unavailable)?;
    let mut request = Request::get(target.as_str())
        .header(header::HOST, authority.as_str())
        .header(header::ACCEPT, STREAM_TYPE)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONNECTION, "close");
    for (name, value) in input.headers {
        request = request.header(*name, value.as_str());
    }
    let socket = socket(&uri).await.ok_or(ReadError::Unavailable)?;
    let request = request
        .body(Full::<Bytes>::default())
        .map_err(|_| ReadError::Unavailable)?;
    let (mut sender, connection) = http1_builder()
        .handshake(TokioIo::new(socket))
        .await
        .map_err(|_| ReadError::Unavailable)?;
    // The command's runtime owns the connection until the reader exits.
    tokio::spawn(connection);
    send_response(&mut sender, request, false)
        .await
        .map_err(|_| ReadError::Unavailable)
}

async fn socket(uri: &Uri) -> Option<BoxStream> {
    let authority = uri.authority()?;
    let host = authority.host().trim_matches(['[', ']']);
    let secure = match uri.scheme_str()? {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let port = if authority.as_str() == authority.host() {
        if secure { 443 } else { 80 }
    } else {
        authority.port_u16().filter(|port| *port != 0)?
    };
    let socket = TcpStream::connect((host, port)).await.ok()?;
    if secure {
        return platform_tls(host, socket).await.ok();
    }
    socket
        .peer_addr()
        .ok()?
        .ip()
        .is_loopback()
        .then_some(Box::new(socket))
}

fn verify(response: &Response<Incoming>) -> Result<()> {
    if response.status() != StatusCode::OK {
        return Err(ReadError::Status(response.status().as_u16()));
    }
    let headers = response.headers();
    let event_stream = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(STREAM_TYPE));
    let unencoded = headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .all(|value| value.as_bytes().eq_ignore_ascii_case(b"identity"));
    if event_stream && unencoded {
        Ok(())
    } else {
        Err(ReadError::Unavailable)
    }
}

async fn receive(mut body: Incoming, output: &mut dyn FnMut(&[u8]) -> bool) -> Result<()> {
    while let Some(frame) = timeout(DEADLINE, body.frame())
        .await
        .map_err(|_| ReadError::Unavailable)?
    {
        let frame = frame.map_err(|_| ReadError::Unavailable)?;
        if let Ok(bytes) = frame.into_data()
            && !output(&bytes)
        {
            return Ok(());
        }
    }
    Ok(())
}
