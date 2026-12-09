#!/usr/bin/env python3
"""Seed a fresh FlynnOS ledger through the binary's own MCP tools (stdio).

usage: mcp_seed.py BINARY LEDGER_FILE
Synthetic data only. Prints one line per step; exits non-zero on any error.
"""
import json
import subprocess
import sys

binary, ledger = sys.argv[1], sys.argv[2]
p = subprocess.Popen(
    [binary, "--data", ledger, "--agent", "seed-bot", "--session", "seed"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
)
_id = 0


def rpc(method, params=None, note=False):
    global _id
    msg = {"jsonrpc": "2.0", "method": method}
    if params is not None:
        msg["params"] = params
    if not note:
        _id += 1
        msg["id"] = _id
    p.stdin.write(json.dumps(msg) + "\n")
    p.stdin.flush()
    if note:
        return None
    while True:
        line = p.stdout.readline()
        if not line:
            sys.exit("server closed")
        r = json.loads(line)
        if r.get("id") == _id:
            return r


def tool(name, args):
    r = rpc("tools/call", {"name": name, "arguments": args})
    if "error" in r:
        sys.exit(f"{name}: {r['error']}")
    res = r["result"]
    text = res["content"][0]["text"]
    if res.get("isError"):
        sys.exit(f"{name} refused: {text[:1500]}")
    try:
        return json.loads(text)
    except ValueError:
        return {"text": text}


rpc("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                   "clientInfo": {"name": "seed", "version": "1"}})
rpc("notifications/initialized", note=True)

n = 0


def batch(ops):
    global n
    n += 1
    plan = tool("plan", {"ops": ops})
    pid = plan.get("plan_id")
    if not pid:
        sys.exit(f"no plan_id: {json.dumps(plan)[:1500]}")
    out = tool("apply", {"plan_id": pid, "idempotency_key": f"k-seed-{n:04d}"})
    print(f"batch {n}: {len(ops)} ops ok")
    return out


def create(handle, kind, subject, parent=None, **fields):
    fields["subject"] = subject
    op = {"op": "create", "kind": kind, "as": handle, "fields": fields}
    if parent:
        op["parent"] = parent
    return op


# TK-003: a maintenance ticket is about an asset. Assets number on their own
# prefix, so this is AS-1 and the FT numbers below are unchanged.
batch([{"op": "create", "kind": "asset", "fields": {"name": "Shed generator"}}])
batch([
    create("$epic", "epic", "Shed power upgrade", status="active", priority="high",
           body="Move the utilities shed to battery plus solar with monitoring."),
    create("$t1", "task", "Mount the charge controller", parent="$epic", status="todo", tags=["solar", "shed"]),
    create("$t2", "task", "Run 6 AWG battery cables", parent="$epic", status="todo", tags=["solar", "wiring"]),
    create("$t3", "task", "Label every breaker", parent="$epic", status="doing", tags=["shed", "safety"]),
    create("$b1", "bug", "Battery gauge reads zero after reboot", status="confirmed",
           priority="urgent", tags=["solar", "monitoring"]),
    create("$b2", "bug", "Dashboard tile shows stale voltage", status="new", tags=["monitoring"]),
    create("$c1", "chore", "Clear leaves from the panel array", parent="$epic", status="todo", tags=["solar"]),
    create("$c2", "chore", "Check generator oil", status="todo", tags=["generator"]),
    create("$p1", "purchase", "Buy 4 fuse blocks", parent="$epic", status="wanted", tags=["wiring", "shed"]),
    create("$p2", "purchase", "Buy a spare 12V sensor", status="wanted", tags=["monitoring"]),
    create("$e1", "errand", "Pick up conduit at the hardware store", status="todo"),
    {**create("$m1", "maintenance", "Replace air filter on the generator", status="todo",
              tags=["generator"]), "links": [{"type": "about", "to": "AS-1"}]},
    create("$bd", "build", "Home Assistant energy panel", status="todo", tags=["monitoring"]),
    create("$d1", "decision", "Lithium or lead-acid for the shed bank?", status="proposed", tags=["solar"]),
    create("$i1", "idea", "Audible alarm when the bank drops under 20%"),
    create("$i2", "idea", "Weather-aware charge schedule"),
    {"op": "ask", "fields": {"subject": "Which breaker size for the inverter feed?",
                             "choices": ["20A", "30A", "40A"]}},
    {"op": "ask", "fields": {"subject": "Is the shed roof rated for 4 more panels?"}},
    {"op": "link", "from": "$b1", "type": "blocks", "to": "$t1"},
    {"op": "link", "from": "$t2", "type": "blocks", "to": "$t1"},
    {"op": "link", "from": "$b2", "type": "blocks", "to": "$bd"},
])
batch([{"op": "close", "id": "FT-11", "expected_version": "v:1", "resolution": "done"},
       {"op": "tag", "id": "FT-8", "tags": ["weekly"]}])
tool("comment", {"comments": [
    {"id": "FT-5", "body": "Seen twice after power loss; the gauge recovers after about an hour."},
    {"id": "FT-14", "body": "Lithium costs more up front; lead-acid is heavier. Leaning lithium."},
], "idempotency_key": "k-seed-comments"})
print("seeded comments")
print("ids:", json.dumps(tool("find", {"queries": [{"fields": ["subject", "kind", "status"], "limit": 50}]}))[:3000])
p.stdin.close()
p.wait(timeout=30)
