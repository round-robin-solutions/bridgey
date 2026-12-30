//! A small HTTP client for the sign-in service: one request per connection, the Web PKI roots built in, so the service
//! stays one static binary on `scratch`. Errors name the step that failed, never a URL, a header or a body.

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST, USER_AGENT};
use hyper::{Method, Request, Uri};
use hyper_util::rt::TokioIo;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

const TIMEOUT: Duration = Duration::from_secs(5);
/// Every answer we read is far smaller.
const MAX_RESPONSE: usize = 256 * 1024;

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// `https`, or plain `http` to this machine.
pub fn is_private_transport(url: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else { return false };
    match uri.scheme_str() {
        Some("https") => uri.host().is_some(),
        Some("http") => uri.host().is_some_and(|h| h == "localhost" || h.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())),
        _ => false,
    }
}

pub async fn send(method: Method, url: &str, bearer: Option<&str>, body: Option<&serde_json::Value>) -> Result<(u16, Bytes), String> {
    tokio::time::timeout(TIMEOUT, send_inner(method, url, bearer, body)).await.map_err(|_| "timed out".to_string())?
}

async fn send_inner(method: Method, url: &str, bearer: Option<&str>, body: Option<&serde_json::Value>) -> Result<(u16, Bytes), String> {
    let uri: Uri = url.parse().map_err(|_| "bad URL")?;
    let tls = uri.scheme_str() == Some("https");
    let host = uri.host().ok_or("bad URL")?.trim_matches(['[', ']']).to_string();
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });
    let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await.map_err(|e| format!("connect: {}", e.kind()))?;
    let stream: Box<dyn Stream> = if tls {
        let name = rustls::pki_types::ServerName::try_from(host).map_err(|_| "bad host name")?;
        Box::new(tokio_rustls::TlsConnector::from(tls_config()).connect(name, tcp).await.map_err(|e| format!("tls: {}", e.kind()))?)
    } else {
        Box::new(tcp)
    };
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(|_| "handshake")?;
    let connection = tokio::spawn(connection);
    let mut request = Request::builder()
        .method(method)
        .uri(uri.path_and_query().map(|p| p.as_str()).unwrap_or("/"))
        .header(HOST, uri.authority().map(|a| a.as_str()).unwrap_or_default())
        .header(USER_AGENT, "bridgey-accounts")
        .header(ACCEPT, "application/json");
    if let Some(token) = bearer {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    let content = match body {
        Some(json) => {
            request = request.header(CONTENT_TYPE, "application/json");
            json.to_string()
        }
        None => String::new(),
    };
    let request = request.body(Full::new(Bytes::from(content))).map_err(|_| "bad request")?;
    let answer = async {
        let response = sender.send_request(request).await.map_err(|_| "no answer")?;
        let status = response.status().as_u16();
        let bytes = Limited::new(response.into_body(), MAX_RESPONSE).collect().await.map_err(|_| "answer cut short or too large")?.to_bytes();
        Ok((status, bytes))
    }
    .await;
    connection.abort();
    answer
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .expect("TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}
