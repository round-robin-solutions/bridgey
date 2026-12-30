//! The ops as one JSON call, for a host that keeps the identity key where only it can use it (Android Keystore, the Mac's
//! key file). When an op needs signatures the answer lists what to sign, and a second call with the signatures does it.
//!
//! The first call only finds out what has to be signed: it runs the op with empty signatures and throws the result away.
//! The second runs the same op again with the same input, the same random bytes and the real signatures, each checked.

use super::engine::{self, Me};
use super::Io;
use crate::b64;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use serde_json::{json, Value};

/// Random bytes: new ones, kept on the tape, or the tape played again.
struct Tape {
    bytes: Vec<u8>,
    at: usize,
    replay: bool,
}

struct Remote {
    tape: Tape,
    asked: Vec<Vec<u8>>,
    signatures: Vec<Vec<u8>>,
}

impl Io for Remote {
    fn random(&mut self, out: &mut [u8]) {
        let tape = &mut self.tape;
        if !tape.replay {
            SystemRandom::new().fill(out).expect("system random");
            tape.bytes.extend_from_slice(out);
        } else {
            // Shorter only for a `resume` somebody edited. Fresh bytes then, and the signatures do not fit.
            match tape.bytes.get(tape.at..tape.at + out.len()) {
                Some(old) => out.copy_from_slice(old),
                None => SystemRandom::new().fill(out).expect("system random"),
            }
            tape.at += out.len();
        }
    }

    fn sign(&mut self, data: &[u8]) -> Vec<u8> {
        let signature = self.signatures.get(self.asked.len()).cloned().unwrap_or_else(|| vec![0; 72]);
        self.asked.push(data.to_vec());
        signature
    }
}

fn error(what: &str) -> Value {
    json!({"ok": false, "error": what})
}

fn run(call: &Value, tape: Vec<u8>, replay: bool, signatures: Vec<Vec<u8>>) -> Option<(Value, Remote)> {
    let me: Me = serde_json::from_value(call["me"].clone()).ok()?;
    let mut io = Remote { tape: Tape { bytes: tape, at: 0, replay }, asked: vec![], signatures };
    let reply = engine::run(&me, call["state"].as_str(), call["now"].as_u64()?, &call["cmd"], &mut io);
    Some((reply, io))
}

/// `{"c":"account",...}` and `{"c":"account.signed",...}`; `None` for any other command.
pub fn command(call: &Value) -> Option<Value> {
    match call["c"].as_str()? {
        "account" => Some(first(call)),
        "account.signed" => Some(second(call).unwrap_or_else(|| error("invalid"))),
        _ => None,
    }
}

fn first(call: &Value) -> Value {
    let Some((reply, io)) = run(call, vec![], false, vec![]) else { return error("invalid") };
    if reply["ok"] != true || io.asked.is_empty() {
        return reply;
    }
    let sign: Vec<String> = io.asked.iter().map(|d| b64::std_encode(d)).collect();
    let resume = json!({"me": call["me"], "state": call["state"], "now": call["now"], "cmd": call["cmd"], "tape": b64::std_encode(&io.tape.bytes)});
    json!({"ok": true, "sign": sign, "resume": resume.to_string()})
}

fn second(call: &Value) -> Option<Value> {
    let resume: Value = serde_json::from_str(call["resume"].as_str()?).ok()?;
    let signatures: Vec<Vec<u8>> = call["signatures"].as_array()?.iter().map(|s| b64::std_decode(s.as_str()?)).collect::<Option<_>>()?;
    let (reply, io) = run(&resume, b64::std_decode(resume["tape"].as_str()?)?, true, signatures)?;
    if reply["ok"] != true {
        return Some(reply);
    }
    let key = b64::std_decode(resume["me"]["key"].as_str()?)?;
    let good = io.asked.len() == io.signatures.len() && io.asked.iter().zip(&io.signatures).all(|(d, s)| UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, &key).verify(d, s).is_ok());
    good.then_some(reply)
}
