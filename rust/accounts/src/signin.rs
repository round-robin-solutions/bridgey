//! Calls to the sign-in service's internal API. It holds the email addresses and its own record of last use, and it
//! deletes unused accounts itself; this service only names the person's ID.

use crate::config::SignIn;
use hyper::body::Bytes;
use hyper::Method;
use serde_json::{json, Value};

/// What became of a request to email someone about their unused account.
#[derive(Debug, PartialEq)]
pub enum Notice {
    /// Sent now or before.
    Sent,
    NoSuchUser,
    /// The sign-in service has seen them within 24 months.
    InUse,
    /// The last email needs a first one, and the sign-in service has no record of it.
    FirstMissing,
}

#[derive(Debug, PartialEq)]
pub enum Scope {
    Narrow,
    /// The realm's own token: it can read addresses and manage accounts, which nobody who breaks in here should get.
    TooWide,
}

impl SignIn {
    /// Tries a route this service has no use for. It is a read that names nobody and stops at its missing parameter,
    /// so the wide token gets a 400 and nothing happens. The narrow one gets a 403 in its own realm.
    pub async fn scope(&self) -> Result<Scope, String> {
        match self.call(Method::GET, "clients/none/grants", None).await?.0 {
            403 => Ok(Scope::Narrow),
            401 => Err("the sign-in service does not know this token in this realm".into()),
            500.. => Err("the sign-in service is not ready".into()),
            _ => Ok(Scope::TooWide),
        }
    }

    /// Asks for the email that says an unused account will be deleted on `delete_on` (YYYY-MM-DD).
    pub async fn unused_notice(&self, subject: &str, notice: i16, delete_on: &str) -> Result<Notice, String> {
        let (status, body) = self.call(Method::POST, &format!("users/{subject}/unused-notice"), Some(json!({ "notice": notice, "deleteOn": delete_on }))).await?;
        let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
        match (status, answer["error"].as_str()) {
            (202, _) => Ok(Notice::Sent),
            // Never `not_found`: that is also what a missing route answers.
            (404, Some("no_such_user")) => Ok(Notice::NoSuchUser),
            (409, Some("in_use")) => Ok(Notice::InUse),
            (409, Some("first_notice_missing")) => Ok(Notice::FirstMissing),
            _ => Err(format!("a notice was answered {status}")),
        }
    }

    /// Whether the person still has an account. Only a whole answer from this realm counts, never a 404.
    pub async fn exists(&self, subject: &str) -> Result<bool, String> {
        let (status, body) = self.call(Method::GET, &format!("users/{subject}/exists"), None).await?;
        let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
        match (status, answer["realm"] == self.realm.as_str(), answer["exists"].as_bool()) {
            (200, true, Some(exists)) => Ok(exists),
            _ => Err(format!("asking whether a person exists was answered {status}")),
        }
    }

    /// A subject is letters, digits, `-` and `_` (checked with the token), so it needs no escaping.
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<(u16, Bytes), String> {
        crate::http::send(method, &format!("{}/internal/realms/{}/{path}", self.url, self.realm), Some(&self.token), body.as_ref()).await
    }
}
