use crate::{BoxStream, Stream};
use rustls_platform_verifier::BuilderVerifierExt;
use std::{io, sync::Arc};
use tokio_rustls::TlsConnector;

/// Authenticate the named peer against the platform's trust policy.
pub async fn platform_tls(host: &str, stream: impl Stream + 'static) -> io::Result<BoxStream> {
    let name =
        rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(io::Error::other)?
    .with_platform_verifier()
    .map_err(io::Error::other)?
    .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    Ok(Box::new(connector.connect(name, stream).await?))
}
