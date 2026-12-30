//! One HTTPS connection to a fixed Microsoft host, kept open between requests. Replies are capped.

use crate::{tls, Failure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1::SendRequest;
use hyper::Request;
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

const REPLY: Duration = Duration::from_secs(20);
const MAXIMUM_REPLY: usize = 1024 * 1024;

pub struct Https {
    config: Arc<ClientConfig>,
    host: String,
    port: u16,
    sender: Option<SendRequest<Full<Bytes>>>,
}

pub struct Reply {
    pub status: u16,
    /// `Null` when the body is not JSON or is over the cap.
    pub json: Value,
}

impl Https {
    pub fn new(config: Arc<ClientConfig>, host: &str, port: u16) -> Https {
        Https { config, host: host.to_string(), port, sender: None }
    }

    pub async fn post_form(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Reply, Failure> {
        let body = fields.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&");
        self.send("POST", path, &[("content-type", "application/x-www-form-urlencoded")], body).await
    }

    pub async fn get(&mut self, path: &str, headers: &[(&str, &str)]) -> Result<Reply, Failure> {
        self.send("GET", path, headers, String::new()).await
    }

    async fn send(&mut self, method: &str, path: &str, headers: &[(&str, &str)], body: String) -> Result<Reply, Failure> {
        let mut request = Request::builder().method(method).uri(path).header("host", &self.host).header("accept", "application/json");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(Full::new(Bytes::from(body))).map_err(|_| Failure::NotAMailServer)?;
        let sent = self.exchange(request).await;
        if sent.is_err() {
            self.sender = None;
        }
        sent
    }

    async fn exchange(&mut self, request: Request<Full<Bytes>>) -> Result<Reply, Failure> {
        let ready = match self.sender.as_mut() {
            Some(sender) => !sender.is_closed() && sender.ready().await.is_ok(),
            None => false,
        };
        if !ready {
            let stream = tls::connect(&self.config, &self.host, self.port).await?;
            let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(|_| Failure::Offline)?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            self.sender = Some(sender);
        }
        let sender = self.sender.as_mut().ok_or(Failure::Offline)?;
        let exchange = async {
            let reply = sender.send_request(request).await.map_err(|_| Failure::Offline)?;
            let status = reply.status().as_u16();
            let body = Limited::new(reply.into_body(), MAXIMUM_REPLY).collect().await.map(|b| b.to_bytes()).unwrap_or_default();
            Ok(Reply { status, json: serde_json::from_slice(&body).unwrap_or(Value::Null) })
        };
        timeout(REPLY, exchange).await.map_err(|_| Failure::Offline)?
    }
}

/// Percent-encoding for a form value or a path part: everything but letters, digits and "-._~".
pub fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
