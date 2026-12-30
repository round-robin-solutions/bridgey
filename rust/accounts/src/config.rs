//! Settings, all from the environment. server/accounts/README.md lists them.

use std::net::SocketAddr;

/// The sign-in service's internal API, for notices about unused accounts and to find out who is gone after a restore.
#[derive(Clone)]
pub struct SignIn {
    pub url: String,
    pub token: String,
    pub realm: String,
}

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub listen: SocketAddr,
    pub internal_listen: SocketAddr,
    pub issuer: String,
    pub audience: String,
    /// Sign-in clients whose tokens are taken. Empty: every client of the realm.
    pub clients: Vec<String>,
    pub jwks_url: String,
    pub trust_proxy: bool,
    pub requests_per_minute: u32,
    /// What the sign-in service presents to this one. Unset: no internal API.
    pub internal_token: Option<String>,
    /// Unset: nobody is told that their account is unused, so none is deleted for it.
    pub sign_in: Option<SignIn>,
}

const PREFIX: &str = "BRIDGEY_ACCOUNTS_";

/// Shorter shared tokens are refused: they guard deletion.
const MIN_TOKEN: usize = 32;

impl Config {
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
        let optional = |name: &str| get(&format!("{PREFIX}{name}")).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let required = |name: &str| optional(name).ok_or_else(|| format!("{PREFIX}{name} is not set"));
        let address = |name: &str, default: &str| {
            optional(name).unwrap_or_else(|| default.into()).parse::<SocketAddr>().map_err(|_| format!("{PREFIX}{name} is not an address and port"))
        };
        let secret = |name: &str| match optional(name) {
            Some(v) if v.len() < MIN_TOKEN => Err(format!("{PREFIX}{name} is shorter than {MIN_TOKEN} characters")),
            other => Ok(other),
        };
        let issuer = required("ISSUER")?;
        let jwks_url = optional("JWKS_URL").unwrap_or_else(|| format!("{}/jwks", issuer.trim_end_matches('/')));
        if !crate::http::is_private_transport(&jwks_url) {
            return Err(format!("{PREFIX}JWKS_URL must be https"));
        }
        let sign_in = match (optional("SIGNIN_URL"), secret("SIGNIN_TOKEN")?) {
            (Some(url), Some(token)) => {
                Some(SignIn { url: url.trim_end_matches('/').into(), token, realm: optional("SIGNIN_REALM").unwrap_or_else(|| "bridgey".into()) })
            }
            (None, None) => None,
            _ => return Err(format!("{PREFIX}SIGNIN_URL and {PREFIX}SIGNIN_TOKEN go together")),
        };
        Ok(Config {
            database_url: required("DATABASE_URL")?,
            listen: address("LISTEN", "0.0.0.0:8080")?,
            internal_listen: address("INTERNAL_LISTEN", "0.0.0.0:8081")?,
            issuer,
            audience: required("AUDIENCE")?,
            clients: optional("CLIENTS").map(|v| v.split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()).unwrap_or_default(),
            jwks_url,
            trust_proxy: match optional("TRUST_PROXY").as_deref() {
                None | Some("false") => false,
                Some("true") => true,
                _ => return Err(format!("{PREFIX}TRUST_PROXY is true or false")),
            },
            requests_per_minute: match optional("REQUESTS_PER_MINUTE") {
                None => 240,
                Some(v) => v.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("{PREFIX}REQUESTS_PER_MINUTE is not a number above 0"))?,
            },
            internal_token: secret("INTERNAL_TOKEN")?,
            sign_in,
        })
    }
}
