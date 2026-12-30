//! Calls to the sign-in service's internal API. It holds the email addresses; this service only names the person's ID.

use crate::config::SignIn;
use hyper::Method;
use serde_json::json;

#[derive(Debug, PartialEq)]
pub enum Answer {
    Done,
    /// No such person, or no such route: ask [SignIn::is_gone] before acting on it.
    NotFound,
}

#[derive(Debug, PartialEq)]
pub enum Scope {
    Narrow,
    /// The realm's own token: it can read addresses and manage accounts, which nobody who breaks in here should get.
    TooWide,
}

impl SignIn {
    /// Tries a route this service has no use for. It is a read that names nobody and stops at its missing parameter,
    /// so the wide token gets a 400 and nothing happens. Only a clear refusal counts as narrow.
    pub async fn scope(&self) -> Result<Scope, String> {
        let url = format!("{}/internal/realms/{}/clients/none/grants", self.url, self.realm);
        match crate::http::send(Method::GET, &url, Some(&self.token), None).await?.0 {
            401 | 403 => Ok(Scope::Narrow),
            500.. => Err("the sign-in service is not ready".into()),
            _ => Ok(Scope::TooWide),
        }
    }

    /// Asks for the email that says an unused account will be deleted on `delete_on` (YYYY-MM-DD).
    pub async fn unused_notice(&self, subject: &str, notice: i16, delete_on: &str) -> Result<Answer, String> {
        self.call(Method::POST, &format!("{}/unused-notice", self.person(subject)), Some(json!({ "notice": notice, "deleteOn": delete_on }))).await
    }

    pub async fn delete_unused(&self, subject: &str) -> Result<Answer, String> {
        self.call(Method::DELETE, &self.person(subject), Some(json!({ "reason": "unused", "approver": "bridgey-accounts" }))).await
    }

    /// Whether the person is really gone. The service gives the same 404 for a person and for a route it does not have,
    /// so one 404 deletes nobody: the plain lookup must say so too, and must refuse a wrong token, which shows that it
    /// is the sign-in service that answered.
    pub async fn is_gone(&self, subject: &str) -> Result<bool, String> {
        let url = self.person(subject);
        if self.call(Method::GET, &url, None).await? == Answer::Done {
            return Ok(false);
        }
        match crate::http::send(Method::GET, &url, Some("not-the-token"), None).await? {
            (401, _) => Ok(true),
            (other, _) => Err(format!("a wrong token was answered {other}, so this is not the sign-in service")),
        }
    }

    /// A subject is letters, digits, `-` and `_` (checked with the token), so it needs no escaping.
    fn person(&self, subject: &str) -> String {
        format!("{}/internal/realms/{}/users/{subject}", self.url, self.realm)
    }

    /// Only the service's own `not_found` can mean there is no such person: a proxy has a 404 of its own.
    async fn call(&self, method: Method, url: &str, body: Option<serde_json::Value>) -> Result<Answer, String> {
        let (status, answer) = crate::http::send(method, url, Some(&self.token), body.as_ref()).await?;
        match status {
            200 | 202 | 204 => Ok(Answer::Done),
            404 if serde_json::from_slice::<serde_json::Value>(&answer).is_ok_and(|v| v["error"] == "not_found") => Ok(Answer::NotFound),
            other => Err(format!("answered {other}")),
        }
    }
}
