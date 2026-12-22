//! How the office's HTTPS is trusted.
//!
//! An office started with its own HTTPS listens with a certificate it made itself, and gives its
//! sessions a loopback address for it. No authority vouches for that certificate, so the Node
//! client skipped verification for every host. This client skips it only where the peer is this
//! machine: a loopback connection never leaves the host, and whoever could answer on it could
//! already read this process's credential. Every other office is verified against the platform's
//! trust policy, exactly as the other native clients do.
use reverie_http::{BoxStream, Stream, platform_tls};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use std::{io, net::IpAddr, sync::Arc};
use tokio_rustls::TlsConnector;

/// Whether the name can only be this machine.
pub(super) fn loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Accepts the certificate a loopback office presents. The handshake signature is still checked,
/// so the peer holds the key of the certificate it shows.
#[derive(Debug)]
struct OwnHost(Arc<CryptoProvider>);

impl ServerCertVerifier for OwnHost {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

async fn own_host(host: &str, stream: impl Stream + 'static) -> io::Result<BoxStream> {
    let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(OwnHost(provider)))
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    Ok(Box::new(connector.connect(name, stream).await?))
}

/// TLS to the office at `host`.
pub(super) async fn office_tls(host: &str, stream: impl Stream + 'static) -> io::Result<BoxStream> {
    if loopback(host) {
        own_host(host, stream).await
    } else {
        platform_tls(host, stream).await
    }
}

#[cfg(test)]
mod tests {
    use super::loopback;

    #[test]
    fn only_this_machine_is_trusted_without_an_authority() {
        for host in ["127.0.0.1", "127.8.9.10", "::1", "localhost", "LOCALHOST"] {
            assert!(loopback(host), "{host}");
        }
        for host in [
            "office.example.org",
            "localhost.example.org",
            "10.0.0.1",
            "100.64.0.1",
            "0.0.0.0",
            "::",
            "host.docker.internal",
            "reverie",
            "",
        ] {
            assert!(!loopback(host), "{host}");
        }
    }
}
