#!/usr/bin/env python3
"""Writes protocol/test-vectors/files-large-v1.json: files over 10 GiB (draft files_large_draft1, docs/protocol.md
"Large files").

limits: the per-file limit without the key (standard) and with it on both ends (large), in bytes.
negotiation: whether large files are on with a peer: the session is on protocol 2 and the peer's latest
features.update shows files_large_draft1 as JSON true (peer holds the key as the map carries it; no key means the map
lacks it). offerSize: whether a single-file files.offer of size bytes is within the limit, with large files on or off;
senders check it before hashing a file and receivers check every offer. Clipboard items and folder entries keep the
standard limit. rust/client, rust/cli, Android and the Mac check every vector. Edit here, then run it.
"""
import json
import pathlib

OUT = pathlib.Path(__file__).resolve().parents[1] / "test-vectors" / "files-large-v1.json"
GIB = 1024 ** 3
STANDARD = 10 * GIB
LARGE = 256 * GIB
KEY = "files_large_draft1"

negotiation = []


def ng(name, peer, expect, protocol2=True):
    negotiation.append({"name": name, "protocol2": protocol2, "peer": peer, "expect": expect})


ng("both show the key on protocol 2", {KEY: True}, True)
ng("the peer shows it false", {KEY: False}, False)
ng("an older peer whose map lacks the key", {}, False)
ng("the key as the string true", {KEY: "true"}, False)
ng("the key as the number 1", {KEY: 1}, False)
ng("the key as null", {KEY: None}, False)
ng("a protocol 1 session, whatever the map says", {KEY: True}, False, protocol2=False)

offer_size = []


def os_(name, size, large, expect):
    offer_size.append({"name": name, "size": size, "large": large, "expect": expect})


os_("an empty file", 0, False, True)
os_("exactly 10 GiB without the key", STANDARD, False, True)
os_("one byte over 10 GiB without the key", STANDARD + 1, False, False)
os_("an 18 GiB film without the key", 18 * GIB, False, False)
os_("an 18 GiB film with the key", 18 * GIB, True, True)
os_("exactly 10 GiB with the key", STANDARD, True, True)
os_("exactly 256 GiB with the key", LARGE, True, True)
os_("one byte over 256 GiB with the key", LARGE + 1, True, False)
os_("1 TiB with the key", 1024 * GIB, True, False)
os_("2^53-1 bytes with the key", 2 ** 53 - 1, True, False)

out = {
    "format": "bridgey.files-large.v1",
    "description": __doc__.strip().split("\n\n")[1],
    "feature": KEY,
    "limits": {"standard": STANDARD, "large": LARGE},
    "negotiation": negotiation,
    "offerSize": offer_size,
}
if __name__ == "__main__":
    OUT.write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(len(negotiation), len(offer_size))
