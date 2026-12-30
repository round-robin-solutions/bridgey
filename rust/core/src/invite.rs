//! Invites `v: 2` for the apps that load this library: two stateless commands on the JSON interface (ffi.rs), so Android
//! and the Mac make and read links with the one strict implementation in `bridgey_connect_proto::invite`.

use bridgey_connect_proto::invite::{Invite, InviteError};
use bridgey_connect_proto::b64;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// 32 bytes from the system's random source.
pub fn new_secret() -> Option<[u8; 32]> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut secret = [0u8; 32];
    SystemRandom::new().fill(&mut secret).ok()?;
    Some(secret)
}

/// The QR code of a link, row by row, `1` for a dark module. No quiet zone: whoever draws it leaves four modules.
pub fn qr_rows(text: &str) -> Vec<String> {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L) else { return vec![] };
    let width = code.width();
    code.to_colors().chunks(width).map(|row| row.iter().map(|c| if *c == qrcode::Color::Dark { '1' } else { '0' }).collect()).collect()
}

pub fn describe(invite: &Invite) -> Value {
    json!({
        "ok": true,
        "version": 2,
        "secret": b64::std_encode(&invite.secret),
        "name": invite.name,
        "platform": invite.platform,
        "expiresAt": invite.expires_s.saturating_mul(1000),
        "label": invite.label(),
        "hash": invite.hash(),
    })
}

/// `{"c":"invite.make","controlUrl","name","platform"}` or `{"c":"invite.read","controlUrl","text"}`; `None` for any other
/// command. A refused link answers `{"ok":false,"error":"invalid|version_1|expired|other_service"}`.
pub fn command(cmd: &Value) -> Option<Value> {
    let text = |key: &str| cmd.get(key).and_then(Value::as_str).unwrap_or_default();
    let refused = |e: InviteError| json!({"ok": false, "error": e.as_str()});
    let now = cmd.get("now").and_then(Value::as_u64).unwrap_or_else(now_ms);
    match text("c") {
        "invite.make" => {
            let made = new_secret().and_then(|s| Invite::new(s, text("controlUrl"), text("name"), text("platform"), now));
            Some(match made {
                Some(invite) => {
                    let mut reply = describe(&invite);
                    let link = invite.link();
                    reply["qr"] = json!(qr_rows(&link));
                    reply["link"] = json!(link);
                    reply
                }
                None => refused(InviteError::Invalid),
            })
        }
        "invite.read" => Some(Invite::read(text("text"), text("controlUrl"), now).map(|i| describe(&i)).unwrap_or_else(refused)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_made_link_reads_back_and_never_for_another_service() {
        let made = command(&json!({"c": "invite.make", "controlUrl": "wss://a/v1/ws", "name": "Office Mac", "platform": "macos"})).unwrap();
        let read = |url: &str| command(&json!({"c": "invite.read", "controlUrl": url, "text": made["link"]})).unwrap();
        for key in ["secret", "label", "hash", "platform", "expiresAt"] {
            assert_eq!(read("wss://a/v1/ws")[key], made[key], "{key}");
        }
        assert_eq!(read("wss://b/v1/ws")["error"], "other_service");
        let rows = made["qr"].as_array().unwrap();
        assert!(rows.len() >= 21 && rows.iter().all(|r| r.as_str().unwrap().len() == rows.len()));
    }
}
