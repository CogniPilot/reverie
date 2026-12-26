//! Bounded HTTP exchange for fixed packaged Office Engine endpoints.
use bytes::Bytes;
use http::{Request, StatusCode};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

pub(crate) const PACKAGED_ENGINE_SOCKET: &str = "/run/reverie-engine/docker.sock";
pub(crate) const HEADER_LIMIT: usize = 16 * 1024;

pub(crate) enum ExchangeError {
    Io,
    BodyLimit,
}

pub(crate) async fn exchange<I: AsyncRead + AsyncWrite + Unpin>(
    io: I,
    request: Request<Full<Bytes>>,
    limit: usize,
) -> Result<(StatusCode, Bytes), ExchangeError> {
    let (mut sender, connection) = http1::Builder::new()
        .max_header_size(HEADER_LIMIT)
        .handshake(TokioIo::new(io))
        .await
        .map_err(|_| ExchangeError::Io)?;
    let read = async {
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| ExchangeError::Io)?;
        let status = response.status();
        let body = Limited::new(response.into_body(), limit)
            .collect()
            .await
            .map_err(|error| {
                if error.is::<LengthLimitError>() {
                    ExchangeError::BodyLimit
                } else {
                    ExchangeError::Io
                }
            })?;
        Ok((status, body.to_bytes()))
    };
    tokio::pin!(read, connection);
    tokio::select! {
        biased;
        result = &mut read => result,
        _ = &mut connection => read.await,
    }
}
