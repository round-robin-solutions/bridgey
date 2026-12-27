#!/usr/bin/env python3
"""Media of every device (media_peers_draft1): shared cases for both ends of media.state and quick.request media.

`state`: what a device that shows another one's player makes of a media.state payload; `expect` null means ignored.
`command`: what the device with the player makes of a quick.request media action and value; `expect` null means refused.
All names are invented.
"""

import base64
import copy
import json
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "test-vectors" / "media-peers-v1.json"
CONTROLS = ["toggle", "pause", "next", "previous", "seek", "volume"]


def vectors():
    state, command = [], []
    base = {"version": 1, "player": "Player", "title": "Track", "artist": "Band", "playing": True, "position": 134,
            "duration": 472, "volume": 60, "detail": "", "controls": CONTROLS}

    def shown(payload, controls=None):
        fields = ("player", "title", "artist", "playing", "position", "duration", "volume", "detail")
        return {**{k: payload[k] for k in fields}, "controls": sorted(payload["controls"] if controls is None else controls)}

    def ok(name, payload, controls=None, artwork=False):
        state.append({"name": name, "plaintext": payload, "expect": {**shown(payload, controls), "artwork": artwork}})

    def bad(name, field, value):
        payload = copy.deepcopy(base)
        payload[field] = value
        state.append({"name": name, "plaintext": payload, "expect": None})

    ok("a phone that plays", base)
    ok("paused, with fewer controls", {**base, "playing": False, "controls": ["toggle", "next"]})
    ok("a live stream has no duration", {**base, "duration": 0, "position": 0, "controls": ["toggle", "pause"]})
    ok("nothing to show", {**base, "player": "Off", "title": "", "artist": "", "playing": False, "position": 0, "duration": 0, "volume": 0, "controls": []})
    ok("no notification access", {**base, "player": "Off", "title": "", "artist": "", "playing": False, "position": 0, "duration": 0, "volume": 0,
                                  "detail": "Allow notification access", "controls": []})
    ok("unknown controls are dropped", {**base, "controls": ["toggle", "eject", 7]}, controls=["toggle"])
    ok("the largest numbers", {**base, "position": 604800, "duration": 604800, "volume": 100})
    without = {k: v for k, v in base.items() if k != "controls"}
    state.append({"name": "without controls every command is offered", "plaintext": without,
                  "expect": {**shown(base), "artwork": False}})
    ok("artwork over 16 KiB is left out", {**base, "artwork": base64.b64encode(b"\xff\xd8\xff" + b"\0" * 16_384).decode()})
    ok("unknown fields are ignored", {**base, "speed": 2})

    bad("unknown version", "version", 2)
    bad("playing is not a boolean", "playing", "yes")
    bad("negative position", "position", -1)
    bad("position too large", "position", 604801)
    bad("position is text", "position", "12")
    bad("position is a fraction", "position", 1.5)
    bad("duration too large", "duration", 604801)
    bad("volume too large", "volume", 101)
    bad("volume is a boolean", "volume", True)
    bad("controls is text", "controls", "toggle")
    for field in ("version", "playing", "position", "duration", "volume"):
        state.append({"name": f"missing {field}", "plaintext": {k: v for k, v in base.items() if k != field}, "expect": None})

    def run(name, action, value, expect):
        command.append({"name": name, "action": action, "value": value, "expect": expect})

    for action in ("toggle", "pause", "next", "previous"):
        run(action, action, "", {"action": action, "amount": None})
    run("seek to the start", "seek", "0", {"action": "seek", "amount": 0})
    run("seek as far as it goes", "seek", "604800", {"action": "seek", "amount": 604800})
    run("silence", "volume", "0", {"action": "volume", "amount": 0})
    run("full volume", "volume", "100", {"action": "volume", "amount": 100})
    run("seek too far", "seek", "604801", None)
    run("seek before the start", "seek", "-1", None)
    run("seek without a place", "seek", "", None)
    run("seek to a fraction", "seek", "1.5", None)
    run("volume over 100", "volume", "101", None)
    run("volume in words", "volume", "loud", None)
    run("an unknown action", "eject", "", None)
    run("no action", "", "", None)
    return {"format": "bridgey.media-peers.v1", "state": state, "command": command}


if __name__ == "__main__":
    payload = vectors()
    OUT.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"{len(payload['state'])} state cases, {len(payload['command'])} command cases")
