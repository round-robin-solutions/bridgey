#!/usr/bin/env python3
"""Vectors for invites `v: 2` and Update all passed on once (docs/protocol.md, `mesh_draft1`).

  python3 protocol/tools/invite_vectors.py          write protocol/test-vectors/invite-v2.json and mesh-updates-v1.json
  python3 protocol/tools/invite_vectors.py --check  exit 1 when a file differs

The derivations are written out here, apart from the Rust code that ships, so the two check each other.
"""
import base64
import hashlib
import hmac
import json
import pathlib
import sys

OUT = pathlib.Path(__file__).resolve().parents[1] / "test-vectors"
URL = "wss://connect.example/v1/ws"
NOW_MS = 1_800_000_000_000
SECRET = bytes(range(0x51, 0x71))


def std(data):
    return base64.b64encode(data).decode()


def url(data):
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


def hkdf(ikm, info):
    prk = hmac.new(bytes(32), ikm, hashlib.sha256).digest()
    return hmac.new(prk, info + b"\x01", hashlib.sha256).digest()


def invites():
    text = json.dumps({"v": 2, "s": url(SECRET), "c": URL, "n": "Office Mac", "p": "macos", "x": NOW_MS // 1000 + 600}, separators=(",", ":"))
    fragment = url(text.encode())
    rdv = url(hmac.new(SECRET, b"bridgey-invite-rdv-v2", hashlib.sha256).digest()[:16])
    link_hash = std(hashlib.sha256(fragment.encode()).digest())
    tunnel = "\0".join(["bridgey-auth-v2", "4f1c2a9e-6b3d-4c8e-9a1f-2d3e4f5a6b7c", "1a2b3c4d-0000-4000-8000-000000000001",
                        "9f8e7d6c-0000-4000-8000-000000000002", "BAAB", "BAAC", std(bytes(range(0x41, 0x61)))]).encode()

    def case(name, body, expect, link=None):
        return {"name": name, "json": body, "link": link or "bridgey://pair#" + url(body.encode()), "expect": expect}

    links = [case(f"from {p}", text.replace("macos", p), "ok") for p in ("macos", "android", "windows", "linux", "cli")] + [
        case("the scheme in capitals", text, "ok", "BRIDGEY://PAIR#" + fragment),
        case("the bare fragment", text, "ok", fragment),
        case("padded base64", text, "invalid", "bridgey://pair#" + fragment + "="),
        case("a platform not on the list", text.replace("macos", "ios"), "invalid"),
        case("a platform in capitals", text.replace("macos", "macOS"), "invalid"),
        case("a key twice", text.replace('"p":"macos"', '"p":"cli","p":"macos"'), "invalid"),
        case("a key twice, one escaped", text.replace('"p":"macos"', '"p":"cli","\\u0070":"macos"'), "invalid"),
        case("the version twice", text.replace('"v":2', '"v":1,"v":2'), "invalid"),
        case("an unknown key", text.replace('"v":2', '"v":2,"t":1'), "invalid"),
        case("no platform", text.replace(',"p":"macos"', ""), "invalid"),
        case("an array", json.dumps([2, url(SECRET), URL, "x", "macos", NOW_MS // 1000 + 600]), "invalid"),
        case("a short secret", text.replace(url(SECRET), "AAAA"), "invalid"),
        case("a name of 65 characters", text.replace("Office Mac", "a" * 65), "invalid"),
        case("version 3", text.replace('"v":2', '"v":3'), "invalid"),
        case("a server's v: 1 invite", text.replace('"v":2', '"v":1').replace("macos", "cli"), "version_1"),
        case("another control service", text.replace("connect.example", "other.example"), "other_service"),
        case("ended now", text.replace(str(NOW_MS // 1000 + 600), str(NOW_MS // 1000)), "expired"),
        case("too far ahead", text.replace(str(NOW_MS // 1000 + 600), str(NOW_MS // 1000 + 661)), "expired"),
    ]
    return {
        "description": "Invites v: 2 (docs/protocol.md, Invites for every device). Written by protocol/tools/invite_vectors.py. "
                       "links are read at nowMs by a device that uses controlUrl. platforms are the kinds a signed pairing.confirm may name.",
        "controlUrl": URL,
        "nowMs": NOW_MS,
        "platforms": ["android", "macos", "windows", "linux", "cli"],
        "invite": {"secret": std(SECRET), "json": text, "link": "bridgey://pair#" + fragment, "label": "invite2:" + rdv, "rdv": rdv,
                   "sigKey": std(hkdf(SECRET, b"bridgey-invite-signal-v2")), "hash": link_hash},
        "transcript": {"tunnel": std(tunnel), "initiatorPlatform": "android", "responderPlatform": "macos",
                       "expected": std(tunnel + f"\0{link_hash}\0android\0macos".encode())},
        "links": links,
    }


def updates():
    request, run = "7e57d00d-0000-4000-8000-0000000000a1", "7e57d00d-0000-4000-8000-0000000000b1"

    def start(name, more, run_id, forward):
        return {"name": name, "plaintext": {"version": 1, "requestId": request, **more}, "expect": {"runId": run_id, "forward": forward}}

    return {
        "description": "Update all passed on once and settings that cross a hop (mesh_draft1; docs/protocol.md). Written by "
                       "protocol/tools/invite_vectors.py. start: updates.start plaintexts and what is read from runId and forward; a bad "
                       "value never drops the message. steps: starts that reach one device in order; mayForward is its own switch for the sender.",
        "start": [
            start("the first hop", {"runId": run, "forward": True}, run, True),
            start("a copy passed on", {"runId": run}, run, False),
            start("an older device", {}, None, False),
            start("forward without a run", {"forward": True}, None, False),
            start("a run that is not a UUID", {"runId": "abc", "forward": True}, None, False),
            start("forward that is not a boolean", {"runId": run, "forward": 1}, run, False),
        ],
        "steps": [
            {"name": "a trusted sender's run is passed on once, whichever way it comes back", "steps": [
                {"from": "a", "forward": True, "mayForward": True, "expect": "update_and_forward"},
                {"from": "b", "forward": False, "mayForward": True, "expect": "seen"},
                {"from": "a", "forward": True, "mayForward": True, "expect": "seen"}]},
            {"name": "a copy passed on goes no further", "steps": [
                {"from": "a", "forward": False, "mayForward": True, "expect": "update_only"}]},
            {"name": "off by default", "steps": [
                {"from": "a", "forward": True, "mayForward": False, "expect": "update_only"}]},
        ],
        "relayedSettings": ["activity.previews", "display.reduce_motion", "files.folder_include_hidden", "files.folder_include_system"],
        "settingsFutureLimitMs": 365 * 24 * 60 * 60 * 1000,
    }


def main(argv):
    stale = False
    for name, build in (("invite-v2.json", invites), ("mesh-updates-v1.json", updates)):
        path, text = OUT / name, json.dumps(build(), indent=2, ensure_ascii=False) + "\n"
        if "--check" in argv:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                print(f"{path.name} is out of date: run python3 protocol/tools/invite_vectors.py")
                stale = True
        else:
            path.write_text(text, encoding="utf-8")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
