//! TLS for every connection: the Mozilla roots, the server's name checked, no way to turn either off.

use crate::Failure;
use rustls::{ClientConfig, RootCertStore};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

const CONNECT: Duration = Duration::from_secs(10);
const HANDSHAKE: Duration = Duration::from_secs(10);

pub fn config() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    config_with(roots)
}

/// The tests' own root; the app has no way to pass one.
pub(crate) fn config_with(roots: RootCertStore) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

/// Connects to `host:port` and finishes the handshake. Nothing is sent before the certificate has been checked.
pub async fn connect(config: &Arc<ClientConfig>, host: &str, port: u16) -> Result<TlsStream<TcpStream>, Failure> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|_| Failure::NotAMailServer)?;
    let addresses: Vec<_> = timeout(CONNECT, tokio::net::lookup_host((host, port))).await.map_err(|_| Failure::Offline)?.map_err(|_| Failure::Offline)?.collect();
    let mut tcp = None;
    for address in addresses {
        if let Ok(Ok(stream)) = timeout(CONNECT, TcpStream::connect(address)).await {
            tcp = Some(stream);
            break;
        }
    }
    let tcp = tcp.ok_or(Failure::Offline)?;
    let _ = tcp.set_nodelay(true);
    let handshake = tokio_rustls::TlsConnector::from(config.clone()).connect(name, tcp);
    timeout(HANDSHAKE, handshake).await.map_err(|_| Failure::Offline)?.map_err(|e| handshake_failure(&e))
}

fn handshake_failure(error: &std::io::Error) -> Failure {
    match error.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
        Some(rustls::Error::InvalidCertificate(_)) => Failure::Certificate,
        Some(_) => Failure::NotAMailServer,
        None => Failure::Offline,
    }
}
