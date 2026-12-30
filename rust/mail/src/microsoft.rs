//! Outlook.com and Microsoft 365: sign-in with Microsoft's device flow, then Microsoft Graph.
//!
//! Graph and not IMAP, because the permission is what a person agrees to: `Mail.Read` can only read mail, while
//! Microsoft's IMAP permission (`IMAP.AccessAsUser.All`) also writes and deletes. Graph has no push without a public
//! server, so the inbox is asked every 20 seconds.

use crate::http::{encode, Https};
use crate::{message, Failure};
use base64::Engine;
use rustls::ClientConfig;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const LOGIN_HOST: &str = "login.microsoftonline.com";
const GRAPH_HOST: &str = "graph.microsoft.com";
/// Personal and work accounts alike.
const TENANT: &str = "/common/oauth2/v2.0";
/// Read mail; stay signed in; the account's own address, to show which one it is.
pub const SCOPE: &str = "https://graph.microsoft.com/Mail.Read offline_access openid profile";
const REMEMBERED: usize = 64;

/// What the person types at Microsoft's page.
pub struct DeviceCode {
    pub url: String,
    pub code: String,
    pub expires: Duration,
    device: Zeroizing<String>,
    interval: Duration,
}

pub struct SignedIn {
    pub user: String,
    pub refresh_token: Zeroizing<String>,
}

/// Asks for a device code.
pub async fn begin(tls: &Arc<ClientConfig>, client_id: &str) -> Result<DeviceCode, Failure> {
    let reply = Https::new(tls.clone(), LOGIN_HOST, 443).post_form(&format!("{TENANT}/devicecode"), &[("client_id", client_id), ("scope", SCOPE)]).await?;
    device_code(reply.status, &reply.json)
}

pub(crate) fn device_code(status: u16, json: &Value) -> Result<DeviceCode, Failure> {
    let text = |key: &str| json.get(key).and_then(Value::as_str);
    let seconds = |key: &str, default: u64| Duration::from_secs(json.get(key).and_then(Value::as_u64).unwrap_or(default));
    // The address goes to the browser: only Microsoft's own, only HTTPS.
    let url = text("verification_uri").filter(|u| {
        let host = u.strip_prefix("https://").and_then(|r| r.split('/').next()).unwrap_or("");
        ["microsoft.com", "microsoftonline.com", "live.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
    });
    match (url, text("user_code"), text("device_code")) {
        (Some(url), Some(code), Some(device)) if status == 200 => Ok(DeviceCode {
            url: url.into(),
            code: code.into(),
            expires: seconds("expires_in", 900),
            device: Zeroizing::new(device.into()),
            interval: seconds("interval", 5).clamp(Duration::from_secs(1), Duration::from_secs(60)),
        }),
        _ if status >= 500 || status == 429 => Err(Failure::Busy),
        _ => Err(Failure::Blocked),
    }
}

/// Waits until the person has signed in, refused, or run out of time.
pub async fn finish(tls: &Arc<ClientConfig>, client_id: &str, code: &DeviceCode) -> Result<SignedIn, Failure> {
    let deadline = Instant::now() + code.expires;
    let mut interval = code.interval;
    let mut https = Https::new(tls.clone(), LOGIN_HOST, 443);
    while Instant::now() < deadline {
        tokio::time::sleep(interval).await;
        let fields = [("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("client_id", client_id), ("device_code", code.device.as_str())];
        let reply = match https.post_form(&format!("{TENANT}/token"), &fields).await {
            Ok(reply) => reply,
            // A short outage while the person is in the browser does not end the sign-in.
            Err(Failure::Offline) => continue,
            Err(failure) => return Err(failure),
        };
        match reply.json.get("error").and_then(Value::as_str) {
            None => {
                let refresh = reply.json.get("refresh_token").and_then(Value::as_str).ok_or(Failure::Blocked)?;
                let user = reply.json.get("id_token").and_then(Value::as_str).and_then(user_name).unwrap_or_default();
                return Ok(SignedIn { user, refresh_token: Zeroizing::new(refresh.into()) });
            }
            Some("authorization_pending") => {}
            Some("slow_down") => interval += Duration::from_secs(5),
            Some("expired_token" | "code_expired") => return Err(Failure::SignInAgain),
            Some(_) => return Err(Failure::Blocked),
        }
    }
    Err(Failure::SignInAgain)
}

/// The address in an ID token, for display only. It came straight from Microsoft over TLS, so its signature adds nothing.
pub(crate) fn user_name(id_token: &str) -> Option<String> {
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?).ok()?;
    let claims: Value = serde_json::from_slice(&claims).ok()?;
    ["preferred_username", "email", "name"].iter().find_map(|k| claims.get(*k)?.as_str()).map(|s| s.chars().take(254).collect())
}

/// One signed-in mailbox.
pub struct Graph {
    login: Https,
    graph: Https,
    client_id: String,
    access: Option<(Zeroizing<String>, Instant)>,
}

/// A new mail's ID and arrival (Unix ms).
pub(crate) struct Listed {
    pub id: String,
    pub at: i64,
}

impl Graph {
    pub fn new(tls: &Arc<ClientConfig>, client_id: &str) -> Graph {
        Graph { login: Https::new(tls.clone(), LOGIN_HOST, 443), graph: Https::new(tls.clone(), GRAPH_HOST, 443), client_id: client_id.into(), access: None }
    }

    /// A working access token; the refresh token in `secret` is replaced when Microsoft gives a new one (`true`).
    async fn refresh(&mut self, secret: &mut Zeroizing<String>) -> Result<bool, Failure> {
        if self.access.as_ref().is_some_and(|(_, until)| Instant::now() < *until) {
            return Ok(false);
        }
        let fields = [("grant_type", "refresh_token"), ("client_id", self.client_id.as_str()), ("refresh_token", secret.as_str()), ("scope", SCOPE)];
        let reply = self.login.post_form(&format!("{TENANT}/token"), &fields).await?;
        let text = |key: &str| reply.json.get(key).and_then(Value::as_str);
        let Some(access) = text("access_token") else {
            return Err(match text("error") {
                Some("invalid_grant" | "interaction_required") => Failure::SignInAgain,
                Some("temporarily_unavailable") => Failure::Busy,
                None => Failure::Busy,
                Some(_) => Failure::Blocked,
            });
        };
        let life = reply.json.get("expires_in").and_then(Value::as_u64).unwrap_or(3600).saturating_sub(120).max(60);
        self.access = Some((Zeroizing::new(access.into()), Instant::now() + Duration::from_secs(life)));
        match text("refresh_token") {
            Some(new) if new != secret.as_str() => {
                *secret = Zeroizing::new(new.into());
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn get(&mut self, path: &str) -> Result<Value, Failure> {
        let (access, _) = self.access.as_ref().ok_or(Failure::SignInAgain)?;
        let bearer = Zeroizing::new(format!("Bearer {}", access.as_str()));
        let reply = self.graph.get(path, &[("authorization", bearer.as_str()), ("prefer", "outlook.body-content-type=\"text\"")]).await?;
        match reply.status {
            200 => Ok(reply.json),
            // Taken back early: the next round asks for a new one, and says so if Microsoft refuses.
            401 => {
                self.access = None;
                Err(Failure::Busy)
            }
            403 => Err(Failure::Blocked),
            404 => Ok(Value::Null),
            _ => Err(Failure::Busy),
        }
    }

    /// The newest mails since `since` (Unix ms), newest first: IDs and times only. `true` when `secret` changed.
    pub(crate) async fn newest(&mut self, secret: &mut Zeroizing<String>, since: i64, top: usize) -> (bool, Result<Vec<Listed>, Failure>) {
        let changed = match self.refresh(secret).await {
            Ok(changed) => changed,
            Err(failure) => return (false, Err(failure)),
        };
        let since = mail_parser::DateTime::from_timestamp(since / 1000).to_rfc3339();
        let filter = encode(&format!("receivedDateTime ge {since}"));
        let path = format!("/v1.0/me/mailFolders/inbox/messages?$filter={filter}&$orderby=receivedDateTime%20desc&$top={top}&$select=id,receivedDateTime");
        let list = self.get(&path).await.map(|json| {
            json.get("value").and_then(Value::as_array).into_iter().flatten().filter_map(|m| {
                let at = mail_parser::DateTime::parse_rfc3339(m.get("receivedDateTime")?.as_str()?)?.to_timestamp() * 1000;
                Some(Listed { id: m.get("id")?.as_str()?.to_string(), at })
            }).collect()
        });
        (changed, list)
    }

    /// One mail, when it looks like it has a code. Graph has no "first part only", so a mail over the reply cap is skipped.
    pub(crate) async fn mail(&mut self, id: &str) -> Result<Option<message::Mail>, Failure> {
        let json = self.get(&format!("/v1.0/me/messages/{}?$select=subject,from,body", encode(id))).await?;
        let text = |path: &str| json.pointer(path).and_then(Value::as_str).unwrap_or("");
        Ok(message::read_parts(text("/from/emailAddress/name"), text("/from/emailAddress/address"), text("/subject"), text("/body/content")))
    }
}

/// The mails already looked at, in memory, oldest out first.
#[derive(Default)]
pub(crate) struct Seen(VecDeque<String>);

impl Seen {
    pub fn contains(&self, id: &str) -> bool {
        self.0.iter().any(|known| known == id)
    }

    pub fn insert(&mut self, id: String) {
        if self.0.len() >= REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back(id);
    }
}
