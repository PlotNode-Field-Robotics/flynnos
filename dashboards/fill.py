#!/usr/bin/env python3
"""Fill the placeholders in the dashboard before it is saved to Home Assistant.

usage: fill.py VALUES_JSON --live LIVE_JSON [--change VIEW]... > filled.json
       fill.py VALUES_JSON --new > filled.json

The values name things on the owner's own network and house, so they are not
in this repository (see README.md). Each @NAME@ in the dashboard is replaced by
the value of NAME. It refuses to write anything while a placeholder has no
value.

LIVE_JSON is what `lovelace/config` returns for the dashboard now. A save
replaces the whole dashboard, so a view that was edited live and not here would
be lost: every live view that this file would change or remove must be named
with --change, or nothing is written. --new is for a dashboard that does not
exist yet."""
import argparse, json, os, re, sys

HOLE = re.compile(r"@([A-Z][A-Z0-9_]*)@")


def fill(text, values):
    bad = sorted(k for k, v in values.items() if not re.fullmatch(r"[a-z0-9_]+", str(v)))
    if bad:
        raise ValueError(f"a value may hold only a-z, 0-9 and _: {', '.join(bad)}")
    missing = sorted(set(HOLE.findall(text)) - set(values))
    if missing:
        raise ValueError(f"no value for: {', '.join(missing)}")
    return HOLE.sub(lambda m: str(values[m.group(1)]), text)


def overwritten(new, live):
    """The live views (by path) that saving `new` would change or remove."""
    views = {v.get("path"): v for v in new["views"]}
    return [str(v.get("path")) for v in live["views"] if views.get(v.get("path")) != v]


def load(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def main(argv):
    p = argparse.ArgumentParser(usage=__doc__)
    p.add_argument("values")
    p.add_argument("--dashboard", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "flynnos.json"))
    group = p.add_mutually_exclusive_group(required=True)
    group.add_argument("--live")
    group.add_argument("--new", action="store_true")
    p.add_argument("--change", action="append", default=[])
    a = p.parse_args(argv[1:])
    try:
        with open(a.dashboard, encoding="utf-8") as f:
            text = fill(f.read(), load(a.values))
        if a.live:
            lost = [v for v in overwritten(json.loads(text), load(a.live)) if v not in a.change]
            if lost:
                raise ValueError(
                    f"the live dashboard differs in: {', '.join(lost)}. Bring those live edits into "
                    "flynnos.json, or name each view this deploy means to replace with --change")
        sys.stdout.write(text)
    except (OSError, ValueError, KeyError) as e:
        sys.exit(f"fill.py: {e}")


if __name__ == "__main__":
    main(sys.argv)
