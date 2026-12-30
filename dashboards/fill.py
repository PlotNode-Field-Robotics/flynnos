#!/usr/bin/env python3
"""Fill the placeholders in the dashboard before it is saved to Home Assistant.

usage: fill.py VALUES_JSON [DASHBOARD_JSON] > filled.json

The values name things on the owner's own network and house, so they are not
in this repository (see README.md). Each @NAME@ in the dashboard is replaced by
the value of NAME. It refuses to write anything while a placeholder has no
value."""
import json, os, re, sys

HOLE = re.compile(r"@([A-Z][A-Z0-9_]*)@")


def fill(text, values):
    bad = sorted(k for k, v in values.items() if not re.fullmatch(r"[a-z0-9_]+", str(v)))
    if bad:
        raise ValueError(f"a value may hold only a-z, 0-9 and _: {', '.join(bad)}")
    missing = sorted(set(HOLE.findall(text)) - set(values))
    if missing:
        raise ValueError(f"no value for: {', '.join(missing)}")
    return HOLE.sub(lambda m: str(values[m.group(1)]), text)


def main(argv):
    if len(argv) not in (2, 3):
        sys.exit(__doc__)
    dash = argv[2] if len(argv) == 3 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "flynnos.json")
    try:
        with open(argv[1], encoding="utf-8") as f:
            values = json.load(f)
        with open(dash, encoding="utf-8") as f:
            sys.stdout.write(fill(f.read(), values))
    except (OSError, ValueError) as e:
        sys.exit(f"fill.py: {e}")


if __name__ == "__main__":
    main(sys.argv)
