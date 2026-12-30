//! Invites `v: 2` (mesh_draft1): pairing with a device somewhere else, by a link or its QR code. The link, its keys and
//! what both ends sign are in `bridgey_connect_proto::invite`; the pairing itself is a first pairing in session.rs, on
//! the one tunnel the core makes for the invite. This file is the life of an invite: one at a time, 10 minutes, used up
//! by the first code it shows, and cancellable until then and after.

use crate::client::{Client, ClientError, Inner};
use crate::events::Event;
use crate::session::InviteTunnel;
use bridgey_connect_proto::invite::Invite;
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The joiner gives up after this long without a tunnel to the inviter.
const REACH_WITHIN: Duration = Duration::from_secs(120);
/// Tunnels that may come and go on one invite before a code shows. More is somebody else trying the link.
const MAX_ATTEMPTS: u32 = 5;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(crate) struct Pending {
    pub id: u64,
    invite: Invite,
    joining: bool,
    /// The session on the invite's tunnel, while there is one.
    pub session: Option<u64>,
    attempts: u32,
    /// The code is on both screens: the invite is used, whatever the answer.
    code_shown: bool,
    /// What the other device says it is, once it has made its offer.
    peer: Option<(String, String)>,
}

impl Pending {
    /// Still good: not past its time, or already at the code (which has its own two minutes).
    pub fn live(&self) -> bool {
        self.code_shown || now_ms() < self.invite.expires_s.saturating_mul(1000)
    }

    /// For the screens: never the link or the secret.
    pub fn to_json(&self) -> Value {
        let (name, platform) = match (&self.peer, self.joining) {
            (Some((name, platform)), _) => (Some(name.as_str()), Some(platform.as_str())),
            (None, true) => (Some(self.invite.name.as_str()), Some(self.invite.platform.as_str())),
            (None, false) => (None, None),
        };
        json!({"id": self.id, "joining": self.joining, "expiresAt": self.invite.expires_s.saturating_mul(1000), "name": name, "platform": platform, "codeShown": self.code_shown})
    }
}

impl Client {
    /// The invite commands of the C ABI (`bridgey_invite`).
    pub fn invite(&self, command: &Value) -> Value {
        let text = |key: &str| command[key].as_str().unwrap_or_default();
        let result = match command["op"].as_str().unwrap_or_default() {
            // An empty `name` leaves this device's out: a link the box service passes on says nothing about it.
            "make" => self.make_invite(command["name"].as_str()),
            "accept" => self.accept_invite(text("link")),
            "cancel" => match command["id"].as_u64().is_some_and(|id| self.inner().end_invite(id, "cancelled")) {
                true => Ok(json!({"ok": true})),
                false => Err("unknown"),
            },
            "usual" => self.turn_on_usual_features(text("deviceId")).map(|_| json!({"ok": true})),
            _ => Err("invalid"),
        };
        result.unwrap_or_else(|e| json!({"ok": false, "error": e}))
    }

    /// A new invite for one of the person's own devices, with `name` in the link or else this device's. It replaces an earlier one, which stops working.
    pub fn make_invite(&self, name: Option<&str>) -> Result<Value, &'static str> {
        let inner = self.inner();
        let url = inner.invite_service()?;
        let secret = bridgey_connect::invite::new_secret().ok_or("invalid")?;
        let invite = Invite::new(secret, &url, &name.map(str::to_string).unwrap_or_else(|| inner.device_name()), inner.platform(), now_ms()).ok_or("invalid")?;
        let link = invite.link();
        let expires_at = invite.expires_s.saturating_mul(1000);
        let id = inner.begin_invite(invite, false);
        Ok(json!({"ok": true, "id": id, "qr": bridgey_connect::invite::qr_rows(&link), "link": link, "expiresAt": expires_at}))
    }

    pub fn accept_invite(&self, link: &str) -> Result<Value, &'static str> {
        let inner = self.inner();
        let url = inner.invite_service()?;
        let mut invite = Invite::read(link, &url, now_ms()).map_err(|e| e.as_str())?;
        if inner.has_invite(&invite.label()) {
            return Err("own");
        }
        // The name is the link's own word and goes on a screen.
        invite.name = crate::session::sanitized_name(Some(&invite.name));
        let answer = json!({"ok": true, "name": invite.name, "platform": invite.platform});
        let id = inner.begin_invite(invite, true);
        Ok(json!({"id": id, "ok": answer["ok"], "name": answer["name"], "platform": answer["platform"]}))
    }

    /// One step for a device of one's own paired by an invite: it follows this device's usual switches from now on. The
    /// switches the person already set for it stay. Never for a server.
    pub fn turn_on_usual_features(&self, device_id: &str) -> Result<(), &'static str> {
        self.inner().usual_features(device_id)
    }
}

impl Inner {
    /// Invites need Connect away from home running with a control service, where the two devices find each other.
    fn invite_service(&self) -> Result<String, &'static str> {
        self.check().map_err(|_: ClientError| "connect_off")?;
        self.connect_service().ok_or("connect_off")
    }

    fn has_invite(&self, label: &str) -> bool {
        self.invite_slot(|slot| slot.as_ref().is_some_and(|i| i.invite.label() == label))
    }

    fn begin_invite(&self, invite: Invite, joining: bool) -> u64 {
        let id = self.next_id();
        let left = Duration::from_millis(invite.expires_s.saturating_mul(1000).saturating_sub(now_ms()));
        let previous = self.invite_slot(|slot| slot.as_ref().map(|i| i.id));
        if let Some(previous) = previous {
            self.end_invite(previous, "replaced");
        }
        self.invite_slot(|slot| *slot = Some(Pending { id, invite, joining, session: None, attempts: 0, code_shown: false, peer: None }));
        self.sync_peers();
        let me = self.arc();
        self.rt.spawn(async move {
            if joining {
                tokio::time::sleep(REACH_WITHIN.min(left)).await;
                if me.invite_slot(|slot| slot.as_ref().is_some_and(|i| i.id == id && i.session.is_none())) {
                    me.end_invite(id, "invite_unreached");
                    return;
                }
                tokio::time::sleep(left.saturating_sub(REACH_WITHIN)).await;
            } else {
                tokio::time::sleep(left).await;
            }
            if me.invite_slot(|slot| slot.as_ref().is_some_and(|i| i.id == id && !i.code_shown)) {
                me.end_invite(id, "invite_expired");
            }
        });
        id
    }

    /// Ends an invite and any pairing on it; false when it is not this one (or already over).
    pub(crate) fn end_invite(&self, id: u64, reason: &str) -> bool {
        let Some(ended) = self.invite_slot(|slot| slot.take_if(|i| i.id == id)) else { return false };
        if let Some(session) = ended.session {
            self.close_unauthenticated(session);
        }
        self.sync_peers();
        // The person's own cancel, or a newer invite here, needs no word back.
        if !matches!(reason, "cancelled" | "replaced") {
            self.emit(Event::PairingFinished { pairing: id, device_id: None, name: ended.peer.map(|p| p.0), ok: false, reason: reason.into() });
        }
        true
    }

    /// What the core looks for: the invite's one rendezvous ID. The joiner is side 0, the tunnel's QUIC client.
    pub(crate) fn invite_peer(&self) -> Option<bridgey_connect::node::PeerConfig> {
        self.invite_slot(|slot| {
            let i = slot.as_ref()?;
            Some(bridgey_connect::node::PeerConfig {
                id: i.invite.label(),
                side: if i.joining { 0 } else { 1 },
                pair_secret: crate::crypto::b64(&i.invite.secret),
                addresses: vec![],
                connected: i.session.is_some() || i.code_shown,
                invite: true,
                invite_version: 2,
            })
        })
    }

    /// The invite's one tunnel, for `session`. Anything else that carries an invite's label is closed.
    pub(crate) fn claim_invite(&self, label: &str, quic_client: bool, session: u64) -> Option<(u64, InviteTunnel)> {
        let platform = self.platform().to_string();
        self.invite_slot(|slot| {
            let i = slot.as_mut().filter(|i| i.invite.label() == label && i.session.is_none() && !i.code_shown && i.live() && i.joining == quic_client)?;
            i.session = Some(session);
            i.attempts += 1;
            Some((i.id, InviteTunnel { hash: i.invite.hash(), platform, expected: i.joining.then(|| i.invite.platform.clone()) }))
        })
    }

    pub(crate) fn invite_code_shown(&self, session: u64, name: &str, platform: Option<String>) {
        let Some(platform) = platform else { return };
        self.invite_slot(|slot| {
            if let Some(i) = slot.as_mut().filter(|i| i.session == Some(session)) {
                i.code_shown = true;
                i.peer = Some((name.to_string(), platform));
            }
        });
    }

    /// A pairing on the invite's tunnel ended without pairing. Once a code has shown the invite is used up; before that
    /// another try may still come, a few times.
    pub(crate) fn invite_session_ended(&self, session: u64, reason: &str) {
        let ended = self.invite_slot(|slot| {
            let i = slot.as_mut().filter(|i| i.session == Some(session))?;
            i.session = None;
            Some((i.id, i.code_shown || i.attempts >= MAX_ATTEMPTS || reason.contains("already_paired")))
        });
        match ended {
            Some((id, true)) => {
                self.end_invite(id, reason);
            }
            Some((_, false)) => self.sync_peers(),
            None => {}
        }
    }
}
