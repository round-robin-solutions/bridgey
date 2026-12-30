#!/usr/bin/env python3
"""Every Shortcuts action in the sources is in the app's App Intents metadata; macOS shows no others.

Usage: check-app-intents.py <App.app> <sources folder>
"""
import json
import re
import sys
from pathlib import Path

ACTION = re.compile(r"\bstruct\s+(\w+)\s*:[^{]*\b(?:AppIntent|SetFocusFilterIntent)\b")


def declared(sources):
    return {name for path in Path(sources).rglob("*.swift") for name in ACTION.findall(path.read_text(encoding="utf-8"))}


def listed(app):
    path = Path(app) / "Contents/Resources/Metadata.appintents/extract.actionsdata"
    if not path.is_file():
        raise SystemExit(f"error: no App Intents metadata: {path}")
    return set(json.loads(path.read_text(encoding="utf-8")).get("actions", {}))


def main(app, sources):
    wanted, found = declared(sources), listed(app)
    if not wanted:
        raise SystemExit(f"error: no App Intents actions in {sources}")
    if wanted - found:
        raise SystemExit("error: actions missing from the App Intents metadata: " + ", ".join(sorted(wanted - found)))
    print("Shortcuts actions: " + ", ".join(sorted(found)))


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    main(*sys.argv[1:])
