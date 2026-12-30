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
        self.member = sha("bridgey-account-device-v1", self.id, self.key, self.seal, self.write, bytes([PLATFORMS[platform]]))

    def uuid(self):
        h = self.id.hex()
        return "-".join([h[:8], h[8:12], h[12:16], h[16:20], h[20:]])

    def signature(self, data):
        return self.private.sign(data, ec.ECDSA(hashes.SHA256(), deterministic_signing=True))

    def fields(self):
        name = self.name.encode()
        return self.id + self.key + self.seal + self.write + bytes([PLATFORMS[self.platform], len(name)]) + name


class Entry:
    """`root`: the ID of the root it belongs to, zeros for a root itself. `paper`: a root's own recovery key."""

    def __init__(self, root, number, who, fields, at=NOW, version=1, paper=None):
        body = bytes([version, number]) + struct.pack(">Q", at) + fields
        signed = b"bridgey-account-entry-v1\0" + root + body
        self.id, signature = hashlib.sha256(signed).digest(), who.signature(signed)
        cosign = paper.signature(b"bridgey-account-root-v1\0" + self.id) if paper else b""
        self.bytes = b"".join(struct.pack(">H", len(part)) + part for part in (body, signature, cosign))


def key_id(key):
    return sha("bridgey-account-key-id-v1", key)


def blob(first, roots, entries):
    return first.id + b"".join(e.bytes for e in roots + sorted(entries, key=lambda e: e.id))


MAC, PHONE, PC, FRIEND = Device(1, "Office Mac", "macos"), Device(2, "Phone", "android"), Device(3, "Study PC", "windows"), Device(4, "Later", "linux")
PAPER, SECOND = Recovery(bytes(range(16))), Recovery(bytes([0xFF] * 16))
K = [bytes([0x10 + i] * 32) for i in range(8)]


def build():
    start = Entry(bytes(32), 1, MAC, MAC.fields() + b"\x01" + PAPER.fields() + bytes(range(16)), paper=PAPER)
    add = lambda who, device, check=0, root=start: Entry(root.id, 3, who, who.member + device.fields() + bytes([check]))
    off = lambda who, device, *keep, at=NOW: Entry(start.id, 4, who, who.member + device.member + bytes([len(keep)]) + b"".join(sorted(k.id for k in keep)), at=at)
    check = lambda who, device: Entry(start.id, 5, who, who.member + device.member)
    three = [add(MAC, PHONE), add(MAC, PC)]
    lists = []

    def case(name, entries, members, waiting=(), removed=(), roots=None, paper=PAPER, kept=None):
        """`kept`: the entries that say something, when some of `entries` do not."""
        roots = roots or [start]
        members = sorted(members, key=lambda d: d.id)
        lists.append({"name": name, "blob": url(blob(start, roots, entries)), "kept": url(blob(start, roots, entries if kept is None else kept)), "members": [d.name for d in members],
                      "waiting": [d.name for d in waiting], "removed": sorted(d.name for d in removed), "recovery": url(paper.sign) if paper else None,
                      "out": url(sha("bridgey-account-out-v1", roots[-1].id, *sorted(d.member for d in removed)))})

    def bad(name, data, error):
        lists.append({"name": name, "blob": url(data), "error": error})

    case("one device", [], [MAC])
    case("three devices", three, [MAC, PHONE, PC])
    case("a removal", three + [off(MAC, PHONE)], [MAC, PC], removed=[PHONE])
    brings = add(PHONE, FRIEND)
    case("what a removed device brought goes too", three + [brings, off(MAC, PHONE)], [MAC, PC], removed=[PHONE], kept=three + [off(MAC, PHONE)])
    case("unless the removal says that it stays", three + [brings, off(MAC, PHONE, brings)], [MAC, PC, FRIEND], removed=[PHONE])
    itself = off(PHONE, PHONE)
    case("and every removal has to say so", three + [brings, off(MAC, PHONE, brings), itself], [MAC, PC], removed=[PHONE], kept=three + [off(MAC, PHONE, brings), itself])
    case("a stolen device takes another off", three + [off(MAC, PHONE), off(PHONE, PC)], [MAC], removed=[PHONE, PC])
    case("two that remove each other are both off", three + [off(PC, PHONE), off(PHONE, PC)], [MAC], removed=[PHONE, PC])
    twice = off(PC, PHONE)
    case("a second removal says nothing more", three + [off(MAC, PHONE), twice], [MAC, PC], removed=[PHONE], kept=three + [off(MAC, PHONE)])
    case("over Tailscale, waiting for a check", three + [add(PHONE, FRIEND, 1)], [MAC, PHONE, PC], waiting=[FRIEND])
    case("a phone cannot check", three + [add(MAC, FRIEND, 1), check(PHONE, FRIEND)], [MAC, PHONE, PC], waiting=[FRIEND], kept=three + [add(MAC, FRIEND, 1)])
    case("checked by a listed computer", three + [add(PHONE, FRIEND, 1), check(PC, FRIEND)], [MAC, PHONE, PC, FRIEND])
    gone = add(PHONE, FRIEND)
    case("off, and the one that brought it too", three + [gone, off(MAC, FRIEND), off(MAC, PHONE)], [MAC, PC], removed=[PHONE, FRIEND])
    restored = Entry(start.id, 3, PAPER, bytes(32) + FRIEND.fields() + b"\0")
    case("restored with the recovery key", three + [restored], [MAC, PHONE, PC, FRIEND])
    again = Entry(bytes(32), 2, PAPER, start.id + PC.fields() + SECOND.fields() + bytes(range(16, 32)), paper=SECOND)
    case("started again with the recovery key", [add(PC, MAC, root=again)], [MAC, PC], roots=[start, again], paper=SECOND)
    plain = Entry(bytes(32), 1, MAC, MAC.fields() + b"\0" + bytes(range(16)))
    lists.append({"name": "without an account", "blob": url(plain.id + plain.bytes), "kept": url(plain.id + plain.bytes), "members": [MAC.name], "waiting": [], "removed": [], "recovery": None,
                  "out": url(sha("bridgey-account-out-v1", plain.id))})
    stranger = add(FRIEND, FRIEND)
    case("a stranger's own word counts for nothing", three + [stranger], [MAC, PHONE, PC], kept=three)

    good = blob(start, [start], three)
    bad("cut short", good[:-1], "invalid")
    bad("another list's name", bytes(32) + good[32:], "invalid")
    planted = Entry(bytes(32), 1, FRIEND, FRIEND.fields() + b"\x01" + PAPER.fields() + bytes(16), paper=SECOND)
    bad("in the name of a recovery key that did not sign", blob(planted, [planted], []), "invalid")
    taken = Entry(bytes(32), 2, SECOND, start.id + PHONE.fields() + SECOND.fields() + bytes(16), paper=SECOND)
    bad("started again with another recovery key", blob(start, [start, taken], []), "invalid")
    bad("a type of a later build", good + Entry(start.id, 9, MAC, b"").bytes, "newer")
    bad("a version of a later build", good + Entry(start.id, 5, MAC, MAC.member + PC.member, version=2).bytes, "newer")

    # The box, locked for the Mac, the phone, the PC and the recovery key.
    entries = three
    list_ = blob(start, [start], entries)
    out = sha("bridgey-account-out-v1", start.id)
    lock = {"by": url(MAC.member), "key": url(key_id(K[1])), "sig": url(MAC.signature(b"bridgey-account-lock-v1\0" + start.id + MAC.member + out + key_id(K[1])))}

    def setting(who, by, key, value, version=1):
        coded = {False: b"\0", True: b"\x01"}[value] if isinstance(value, bool) else b"\x02" + bytes([len(value)]) + value.encode()
        signed = b"bridgey-account-setting-v1\0" + start.id + by.member + struct.pack(">QQ", NOW, version) + bytes([len(key)]) + key.encode() + coded
        return {"v": 1, "value": value, "changedAt": NOW, "version": version, "by": url(by.member), "sig": url(who.signature(signed))}

    settings = {
        "display.reduce_motion": setting(PHONE, PHONE, "display.reduce_motion", True),
        "files.folder_conflict": setting(MAC, MAC, "files.folder_conflict", "merge"),
        "files.folder_include_hidden": setting(FRIEND, MAC, "files.folder_include_hidden", True),
    }
    own_json = json.dumps({"name": "Phone", "switches": {MAC.uuid(): {"files": True}}, "keeps": {"display.reduce_motion": False}}, separators=(",", ":"))
    own_signed = b"bridgey-account-own-v1\0" + PHONE.member + struct.pack(">Q", NOW) + own_json.encode()
    own = {url(PHONE.member): {"changedAt": NOW, "json": own_json, "signature": std(PHONE.signature(own_signed))}}
    header = b"BRGB\x01" + key_id(K[1]) + bytes([4])
    info = b"bridgey-account-wrap-v1\0" + key_id(K[1])
    for i, to in enumerate([MAC.seal, PHONE.seal, PC.seal, PAPER.seal]):
        enc, sealed = hpke_seal(to, info, K[1], X25519PrivateKey.from_private_bytes(bytes([0x31 + i] * 32)))
        header += sha("bridgey-account-wrap-v1", to, key_id(K[1]))[:8] + enc + sealed
    section = lambda tag, body: bytes([tag]) + struct.pack(">I", len(body)) + body
    text = lambda v: json.dumps(v, separators=(",", ":")).encode()
    plain = section(1, list_) + section(4, text(lock)) + section(2, text(settings)) + section(3, text(own)) + section(200, b"later")
    plain += bytes(-len(plain) % 4096)
    nonce = bytes(range(12))
    box = header + nonce + AESGCM(hkdf(K[1], b"", b"bridgey-account-box-v1")).encrypt(nonce, plain, header)

    devices = [{"name": d.name, "platform": d.platform, "deviceId": d.uuid(), "key": std(d.key), "seed": url(d.seed), "seal": url(d.seal), "write": url(d.write), "member": url(d.member)} for d in (MAC, PHONE, PC, FRIEND)]
    good = PAPER.text()
    vectors = {
        "description": "Accounts and Continue with Tailscale (docs/protocol.md, account_draft1). Written by protocol/tools/account_vectors.py. Bytes are base64url; identity keys and "
                       "own signatures are standard base64. lists: a list as it travels, who is on it, and what a device keeps of it (`kept`), or why it is refused as a first copy. box: opened with the seed of a listed device or the recovery key.",
        "recovery": [{"secret": url(r.secret), "text": r.text(), "sign": url(r.sign), "seal": url(r.seal), "write": url(r.write)} for r in (PAPER, SECOND)],
        "recoveryTexts": [
            {"text": good, "expect": "ok"}, {"text": good.lower().replace("-", " "), "expect": "ok"}, {"text": good.replace("0", "o").replace("1", "I"), "expect": "ok"},
            {"text": good[:-1], "expect": "length"}, {"text": good + "0", "expect": "length"}, {"text": "", "expect": "length"},
            {"text": good[:-1] + "U", "expect": "characters"}, {"text": good[:-1] + ("0" if good[-1] != "0" else "2"), "expect": "check"},
        ],
        "devices": devices,
        "lists": lists,
        "box": {"now": NOW, "seed": url(PHONE.seed), "recoveryKey": good, "boxKey": url(K[1]), "lock": lock, "list": url(list_), "settings": settings, "settingsThatCount": 2, "own": own, "bytes": url(box)},
    }
    state = {
        "description": "What the session client keeps as `account`, in the first build that had accounts. Written by protocol/tools/account_vectors.py. The Mac and the phone keep the same text.",
        "now": NOW,
        "me": {"deviceId": MAC.uuid(), "key": std(MAC.key), "platform": MAC.platform, "name": MAC.name},
        "members": [MAC.name, PHONE.name, PC.name],
        "state": {"version": 1, "mode": "on", "account": True, "tailscale": False, "seed": url(MAC.seed), "list": url(list_), "lock": lock, "lockOut": url(out), "keys": [url(K[1])],
                  "recoveryUnsaved": False, "unconfirmed": False, "since": 0, "expect": None, "helpers": [], "joins": {}, "invited": {}, "forgotten": [], "dropped": [], "repaired": [],
                  "seats": {d.uuid(): {"key": std(d.key), "member": url(d.member), "name": d.name, "at": NOW, "by": None if d is MAC else url(MAC.member), "byName": None if d is MAC else MAC.name,
                                          "via": "start" if d is MAC else "account"} for d in (MAC, PHONE, PC)}, "doubles": [], "refused": {}, "last": None, "pieces": None, "writer": None,
                  "settings": {k: settings[k] for k in ("display.reduce_motion", "files.folder_conflict")}, "own": own, "pending": False,
                  "server": {"revision": "cmV2aXNpb24tMDAwMDAwMQ", "state": "", "data": "", "key": "", "recovery": url(PAPER.write), "marks": []}, "writing": None, "extra": []},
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
