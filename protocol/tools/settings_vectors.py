#!/usr/bin/env python3
"""Settings sync's rules from 1.2 (docs/folders-and-settings-sync.md 8.6), as cases every app checks its own code against.

  python3 protocol/tools/settings_vectors.py          write protocol/test-vectors/settings-sync-1.2.json
  python3 protocol/tools/settings_vectors.py --check  fail when the file differs
"""
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
FILE = ROOT / "protocol" / "test-vectors" / "settings-sync-1.2.json"
CONTROL = ["feature.remote_input", "feature.mac_actions", "feature.screen"]


def stamp(at, version, by):
    return {"changedAt": at, "version": version, "changedBy": by}


def build():
    now = 1_798_600_000_000
    catch_up = [
        ("the later change wins", stamp(now, 2, "a"), stamp(now + 1, 2, "b"), 0, True),
        ("an earlier change does not", stamp(now + 1, 2, "a"), stamp(now, 9, "b"), 0, False),
        ("at the same time the higher version wins", stamp(now, 2, "a"), stamp(now, 3, "b"), 0, True),
        ("then the larger device ID", stamp(now, 2, "a"), stamp(now, 2, "b"), 0, True),
        ("the same change is not taken twice", stamp(now, 2, "a"), stamp(now, 2, "a"), 0, False),
        ("a value nobody chose is never taken", stamp(now, 2, "a"), stamp(now + 1, 0, ""), 0, False),
        ("the value Keep mine declined stays declined", stamp(1, 1, "a"), stamp(now, 2, "b"), now, False),
        ("a later change than that is taken", stamp(1, 1, "a"), stamp(now + 1, 3, "b"), now, True),
        ("an upgrade stamp has no time of its own", stamp(1, 1, "a"), stamp(1, 1, "b"), 0, False),
    ]
    # source: where the record came from. relays: the receiver is a device of one's own in full.
    pass_on = [
        ("a change made here goes to every device", "feature.calls", "here", False, True),
        ("a change made here to a control setting too, where those sync", "feature.screen", "here", True, True),
        ("back to the device it came from", "feature.calls", "that_peer", False, True),
        ("between two devices of one's own", "feature.calls", "own_device", True, True),
        ("not to a device paired by link, a guest or a server", "feature.calls", "own_device", False, False),
        ("not from one, whoever is asking", "feature.calls", "blocked", True, False),
    ] + [("a control setting never crosses a third device", key, "own_device", True, False) for key in CONTROL]
    return {
        "description": "Settings sync rules from 1.2 (docs/folders-and-settings-sync.md 8.6). Written by protocol/tools/settings_vectors.py. "
        "controlKeys never pass through a third device and never go in signed records. catchUp: whether a device that was away takes remote over the "
        "value chosen here; settled is the newest change already declined here. passOn: whether a record may go to a peer that is not on the same list.",
        "controlKeys": CONTROL,
        "futureLimitMs": 365 * 24 * 60 * 60 * 1000,
        "catchUp": [{"name": n, "local": a, "remote": b, "settled": s, "expect": e} for n, a, b, s, e in catch_up],
        "passOn": [{"name": n, "key": k, "source": src, "relays": r, "expect": e} for n, k, src, r, e in pass_on],
    }


def main():
    text = json.dumps(build(), indent=2, ensure_ascii=False) + "\n"
    if "--check" in sys.argv:
        if not FILE.exists() or FILE.read_text(encoding="utf-8") != text:
            sys.exit(f"{FILE.name} is out of date: run protocol/tools/settings_vectors.py")
        print(f"{FILE.name}: up to date")
        return
    FILE.write_text(text, encoding="utf-8")
    print(f"wrote {FILE.name}")


if __name__ == "__main__":
    main()
