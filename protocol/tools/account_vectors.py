#!/usr/bin/env python3
"""Vectors for accounts and Continue with Tailscale (docs/protocol.md, `account_draft1`).

  python3 protocol/tools/account_vectors.py          write protocol/test-vectors/account-v1.json and the stored state sample
  python3 protocol/tools/account_vectors.py --check  exit 1 when a file differs

Everything is written out here from the document, HPKE (RFC 9180) included, apart from the Rust code that ships, so the two
check each other. Who is listed in each list is written by hand, not worked out. All keys are made up.
"""
import base64
import hashlib
import hmac
import json
import pathlib
import struct
import sys

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

ROOT = pathlib.Path(__file__).resolve().parents[1] / "test-vectors"
NOW = 1_800_000_000_000
PLATFORMS = {"android": 1, "ios": 2, "macos": 3, "windows": 4, "linux": 5}


def std(b):
    return base64.b64encode(b).decode()


def url(b):
    return base64.urlsafe_b64encode(b).decode().rstrip("=")


def sha(domain, *parts):
    return hashlib.sha256(domain.encode() + b"\0" + b"".join(parts)).digest()


def extract(salt, ikm):
    return hmac.new(salt or bytes(32), ikm, hashlib.sha256).digest()


def expand(prk, info, n):
    out, block, i = b"", b"", 1
    while len(out) < n:
        block = hmac.new(prk, block + info + bytes([i]), hashlib.sha256).digest()
        out, i = out + block, i + 1
    return out[:n]


def hkdf(ikm, salt, info):
    return expand(extract(salt, ikm), info, 32)


# HPKE, RFC 9180: DHKEM(X25519, HKDF-SHA256), HKDF-SHA256, AES-256-GCM, base mode.
KEM = b"KEM" + struct.pack(">H", 0x20)
SUITE = b"HPKE" + struct.pack(">HHH", 0x20, 1, 2)


def lextract(suite, salt, label, ikm):
    return extract(salt, b"HPKE-v1" + suite + label + ikm)


def lexpand(suite, prk, label, info, n):
    return expand(prk, struct.pack(">H", n) + b"HPKE-v1" + suite + label + info, n)


def raw(public):
    return public.public_bytes(Encoding.Raw, PublicFormat.Raw)


def seal_pair(ikm):
    return X25519PrivateKey.from_private_bytes(lexpand(KEM, lextract(KEM, b"", b"dkp_prk", ikm), b"sk", b"", 32))


def hpke_seal(to, info, plain, ephemeral):
    enc = raw(ephemeral.public_key())
    prk = lextract(KEM, b"", b"eae_prk", ephemeral.exchange(X25519PublicKey.from_public_bytes(to)))
    shared = lexpand(KEM, prk, b"shared_secret", enc + to, 32)
    context = b"\0" + lextract(SUITE, b"", b"psk_id_hash", b"") + lextract(SUITE, b"", b"info_hash", info)
    secret = lextract(SUITE, shared, b"secret", b"")
    key, nonce = lexpand(SUITE, secret, b"key", context, 32), lexpand(SUITE, secret, b"base_nonce", context, 12)
    return enc, AESGCM(key).encrypt(nonce, plain, b"")


class Recovery:
    ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"

    def __init__(self, secret):
        self.secret = secret
        part = lambda info: hkdf(secret, b"bridgey-recovery-v1", info)
        self.sign_key, self.write_key = Ed25519PrivateKey.from_private_bytes(part(b"sign")), Ed25519PrivateKey.from_private_bytes(part(b"write"))
        self.sign, self.write = raw(self.sign_key.public_key()), raw(self.write_key.public_key())
        self.seal = raw(seal_pair(part(b"seal")).public_key())

    def text(self):
        check = int.from_bytes(sha("bridgey-recovery-check-v1", self.secret)[:2], "big") >> 4
        n = int.from_bytes(self.secret, "big") << 12 | check
        chars = "".join(self.ALPHABET[n >> 5 * i & 31] for i in reversed(range(28)))
        return "-".join(chars[i:i + 4] for i in range(0, 28, 4))

    def signature(self, data):
        return self.sign_key.sign(data)

    def fields(self):
        return self.sign + self.seal + self.write


class Device:
    def __init__(self, n, name, platform):
        self.name, self.platform = name, platform
        self.private = ec.derive_private_key(int.from_bytes(hashlib.sha256(b"vector device %d" % n).digest(), "big") >> 1, ec.SECP256R1())
        self.key = self.private.public_key().public_bytes(Encoding.X962, PublicFormat.UncompressedPoint)
        self.id = bytes([n] * 6 + [0x40 | n, n, 0x80 | n] + [n] * 7)
        self.seed = bytes([0xA0 + n] * 32)
        part = lambda info: hkdf(self.seed, b"bridgey-account-device-v1", info)
        self.seal, self.write = raw(seal_pair(part(b"seal")).public_key()), raw(Ed25519PrivateKey.from_private_bytes(part(b"write")).public_key())
        self.target = sha("bridgey-account-device-v1", self.id, self.key)

    def uuid(self):
        h = self.id.hex()
        return "-".join([h[:8], h[8:12], h[12:16], h[16:20], h[20:]])

    def signature(self, data):
        return self.private.sign(data, ec.ECDSA(hashes.SHA256(), deterministic_signing=True))

    def fields(self):
        name = self.name.encode()
        return self.id + self.key + self.seal + self.write + bytes([PLATFORMS[self.platform], len(name)]) + name


class Entry:
    def __init__(self, number, who, signer, prev, fields, at=NOW, version=1):
        body = bytes([version, number]) + signer + struct.pack(">Q", at) + bytes([len(prev)]) + b"".join(sorted(p.id for p in prev)) + fields
        signed = b"bridgey-account-entry-v1\0" + body
        self.id, signature = hashlib.sha256(signed).digest(), who.signature(signed)
        self.bytes = struct.pack(">H", len(body)) + body + struct.pack(">H", len(signature)) + signature


def key_id(key):
    return sha("bridgey-account-key-id-v1", key)


def new_key(epoch, key):
    return struct.pack(">I", epoch) + key_id(key)


def by_device(entry):
    return b"\x01" + entry.id


def by_recovery(entry):
    return b"\x02" + entry.id


def blob(entries):
    return entries[0].id + b"".join(e.bytes for e in entries)


MAC, PHONE, PC, FRIEND = Device(1, "Office Mac", "macos"), Device(2, "Phone", "android"), Device(3, "Study PC", "windows"), Device(4, "Later", "linux")
PAPER, SECOND = Recovery(bytes(range(16))), Recovery(bytes([0xFF] * 16))
K = [bytes([0x10 + i] * 32) for i in range(8)]


def build():
    start = Entry(1, MAC, b"\0", [], MAC.fields() + bytes(range(16)) + new_key(1, K[1]))
    add = lambda who, at_, seen, device, via=1: Entry(2, who, by_device(at_), seen, device.fields() + bytes([via]))
    phone = add(MAC, start, [start], PHONE)
    pc = add(MAC, start, [phone], PC)
    paper = Entry(5, MAC, by_device(start), [pc], PAPER.fields())
    three = [start, phone, pc]
    off = lambda who, at_, seen, device, epoch, key: Entry(3, who, by_device(at_), seen, device.target + new_key(epoch, key))
    lists = []

    def case(name, entries, members, waiting=(), recovery=0, key=(1, K[1]), clean=True):
        lists.append({"name": name, "blob": url(blob(entries)), "ids": [url(e.id) for e in entries], "members": [d.name for d in members], "waiting": [d.name for d in waiting],
                      "recoveryKeys": recovery, "epoch": key[0], "keyId": url(key_id(key[1])), "keyClean": clean})

    def bad(name, data, error):
        lists.append({"name": name, "blob": url(data), "error": error})

    case("one device", [start], [MAC])
    case("three devices", three, [MAC, PHONE, PC])
    gone = off(MAC, start, [pc], PHONE, 2, K[2])
    case("a removal and a new box key", three + [gone], [MAC, PC], key=(2, K[2]))
    unseen = add(PHONE, phone, [pc], FRIEND)
    case("a device added by a removed one, unseen by the remover", three + [gone, unseen], [MAC, PC], key=(2, K[2]))
    seen = off(MAC, start, [unseen], PHONE, 2, K[2])
    case("the same, seen by the remover, stays", three + [unseen, seen], [MAC, PC, FRIEND], key=(2, K[2]))
    back = add(MAC, start, [gone], PHONE)
    bomb = off(PHONE, phone, [pc], PC, 2, K[3])
    again = add(MAC, start, [gone, bomb], PC)
    case("a stolen device takes another off", three + [gone, bomb], [MAC], key=(2, K[2]), clean=False)
    case("added back by someone who knew of the removal", three + [gone, back], [MAC, PHONE, PC], key=(2, K[2]))
    late = Entry(3, PHONE, by_device(phone), [pc], PC.target + new_key(2, K[4]), at=NOW + 1)
    case("and not a second time", three + [gone, bomb, again, late], [MAC, PC], key=(2, K[2]), clean=False)
    other = off(PC, pc, [pc], PHONE, 2, K[5])
    mac_off_phone = off(MAC, start, [pc], PHONE, 2, K[2])
    winner = min([(key_id(K[2]), K[2]), (key_id(K[5]), K[5])])[1]
    case("two removals at once", three + [mac_off_phone, other], [MAC, PC], key=(2, winner), clean=False)
    fresh = Entry(7, PC, by_device(pc), [mac_off_phone, other], new_key(3, K[6]))
    case("and the key made after both", three + [mac_off_phone, other, fresh], [MAC, PC], key=(3, K[6]))
    phone_adds = add(PHONE, phone, [pc], FRIEND, via=2)
    case("over Tailscale, waiting for a check", three + [phone_adds], [MAC, PHONE, PC], waiting=[FRIEND])
    check = Entry(4, PC, by_device(pc), [phone_adds], FRIEND.target)
    case("checked by a listed computer", three + [phone_adds, check], [MAC, PHONE, PC, FRIEND])
    second = Entry(5, PHONE, by_device(phone), [paper], SECOND.fields())
    case("a recovery key", three + [paper], [MAC, PHONE, PC], recovery=1)
    case("a second one beside it", three + [paper, second], [MAC, PHONE, PC], recovery=2)
    settle = Entry(8, PC, by_device(pc), [second], second.id)
    case("settled by another device", three + [paper, second, settle], [MAC, PHONE, PC], recovery=1)
    maker_off = off(MAC, start, [second], PHONE, 2, K[2])
    case("ended with its maker", three + [paper, second, maker_off], [MAC, PC], recovery=1, key=(2, K[2]))
    restored = Entry(2, PAPER, by_recovery(paper), [paper], FRIEND.fields() + b"\x03")
    case("restored with the recovery key", three + [paper, restored], [MAC, PHONE, PC, FRIEND], recovery=1)

    bad("cut short", blob(three)[:-1], "invalid")
    bad("another list's name", bytes(32) + blob(three)[32:], "invalid")
    bad("an entry nobody listed signed", blob(three + [Entry(2, FRIEND, by_device(start), [pc], FRIEND.fields() + b"\x01")]), "invalid")
    bad("an entry that skips an epoch", blob(three + [off(MAC, start, [pc], PHONE, 3, K[2])]), "invalid")
    bad("settled by its maker", blob(three + [paper, second, Entry(8, PHONE, by_device(phone), [second], second.id)]), "invalid")
    bad("a type of a later build", blob(three + [Entry(9, MAC, by_device(start), [pc], b"")]), "newer")
    bad("a version of a later build", blob(three + [Entry(7, MAC, by_device(start), [pc], new_key(2, K[2]), version=2)]), "newer")

    # The box, locked for the Mac, the phone, the PC and the recovery key.
    entries = three + [paper]

    def setting(who, entry, key, value, version=1):
        coded = {False: b"\0", True: b"\x01"}[value] if isinstance(value, bool) else b"\x02" + bytes([len(value)]) + value.encode()
        signed = b"bridgey-account-setting-v1\0" + start.id + entry.id + struct.pack(">QQ", NOW, version) + bytes([len(key)]) + key.encode() + coded
        return {"v": 1, "value": value, "changedAt": NOW, "version": version, "by": url(entry.id), "sig": url(who.signature(signed))}

    settings = {
        "display.reduce_motion": setting(PHONE, phone, "display.reduce_motion", True),
        "files.folder_conflict": setting(MAC, start, "files.folder_conflict", "merge"),
        "files.folder_include_hidden": setting(FRIEND, start, "files.folder_include_hidden", True),
    }
    own_json = json.dumps({"name": "Phone", "switches": {MAC.uuid(): {"files": True}}, "keeps": {"display.reduce_motion": False}}, separators=(",", ":"))
    own_signed = b"bridgey-account-own-v1\0" + PHONE.target + struct.pack(">Q", NOW) + own_json.encode()
    own = {url(PHONE.target): {"changedAt": NOW, "json": own_json, "signature": std(PHONE.signature(own_signed))}}
    header = b"BRGB\x01" + new_key(1, K[1]) + bytes([4])
    info = b"bridgey-account-wrap-v1\0" + new_key(1, K[1])
    for i, to in enumerate([MAC.seal, PHONE.seal, PC.seal, PAPER.seal]):
        enc, sealed = hpke_seal(to, info, K[1], X25519PrivateKey.from_private_bytes(bytes([0x31 + i] * 32)))
        header += sha("bridgey-account-wrap-v1", to, key_id(K[1]))[:8] + enc + sealed
    section = lambda tag, body: bytes([tag]) + struct.pack(">I", len(body)) + body
    text = lambda v: json.dumps(v, separators=(",", ":")).encode()
    plain = section(1, blob(entries)) + section(2, text(settings)) + section(3, text(own)) + section(200, b"later")
    plain += bytes(-len(plain) % 4096)
    nonce = bytes(range(12))
    box = header + nonce + AESGCM(hkdf(K[1], b"", b"bridgey-account-box-v1")).encrypt(nonce, plain, header)

    devices = [{"name": d.name, "platform": d.platform, "deviceId": d.uuid(), "key": std(d.key), "seed": url(d.seed), "seal": url(d.seal), "write": url(d.write), "target": url(d.target)} for d in (MAC, PHONE, PC, FRIEND)]
    good = PAPER.text()
    vectors = {
        "description": "Accounts and Continue with Tailscale (docs/protocol.md, account_draft1). Written by protocol/tools/account_vectors.py. Bytes are base64url; identity keys and "
                       "own signatures are standard base64. lists: a list as it travels and who is on it, or why it is refused as a first copy. box: opened with the seed of a listed device or the recovery key.",
        "recovery": [{"secret": url(r.secret), "text": r.text(), "sign": url(r.sign), "seal": url(r.seal), "write": url(r.write)} for r in (PAPER, SECOND)],
        "recoveryTexts": [
            {"text": good, "expect": "ok"}, {"text": good.lower().replace("-", " "), "expect": "ok"}, {"text": good.replace("0", "o").replace("1", "I"), "expect": "ok"},
            {"text": good[:-1], "expect": "length"}, {"text": good + "0", "expect": "length"}, {"text": "", "expect": "length"},
            {"text": good[:-1] + "U", "expect": "characters"}, {"text": good[:-1] + ("0" if good[-1] != "0" else "2"), "expect": "check"},
        ],
        "devices": devices,
        "lists": lists,
        "box": {"now": NOW, "seed": url(PHONE.seed), "recoveryKey": good, "boxKey": url(K[1]), "list": url(blob(entries)), "settings": settings, "settingsThatCount": 2, "own": own, "bytes": url(box)},
    }
    state = {
        "description": "What the session client keeps as `account`, in the first build that had accounts. Written by protocol/tools/account_vectors.py. The Mac and the phone keep the same text.",
        "now": NOW,
        "me": {"deviceId": MAC.uuid(), "key": std(MAC.key), "platform": MAC.platform, "name": MAC.name},
        "members": [MAC.name, PHONE.name, PC.name],
        "state": {"version": 1, "mode": "on", "account": True, "tailscale": False, "seed": url(MAC.seed), "list": url(blob(entries)), "keys": [url(K[1])], "recoveryUnsaved": False,
                  "unconfirmed": False, "expect": None, "helpers": [], "joins": {}, "invited": {}, "forgotten": [], "dropped": [], "notices": {},
                  "settings": {k: settings[k] for k in ("display.reduce_motion", "files.folder_conflict")}, "own": own,
                  "server": {"revision": "cmV2aXNpb24tMDAwMDAwMQ", "heads": [url(paper.id)], "data": ""}, "writing": None, "extra": []},
    }
    return {"account-v1.json": vectors, "migrations/client/account.v1.json": state}


def main(argv):
    stale = False
    for name, value in build().items():
        path, text = ROOT / name, json.dumps(value, indent=2, ensure_ascii=False) + "\n"
        if "--check" in argv:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                print(f"{name} is out of date: run python3 protocol/tools/account_vectors.py")
                stale = True
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
