---
id: flynnosd.records
kind: settings
summary: The [records] part of the service settings: when sessions get a checkpoint, when handoffs lapse, who may import, and which rules each surface sees
spec_hash: 54085fa682831846
---

# flynnosd.records

The `[records]` part of the service settings (`flynnosd.toml`) tunes the notes FlynnOS keeps for itself: checkpoints, handoffs, imported old decisions and the rules a session is shown. You would touch it when sessions write notes too soon or too late, or when a new agent should see the code rules and not the planning ones. Nothing here can lose data or open a door. Every key is optional, and with no `[records]` part the defaults below apply.

To change one safely, edit `flynnos.toml` (these keys go under `[service.records]`), run `flynnos check`, then `flynnos apply --why "reason" --restart`. The service reads `[records]` once when it starts, so a change needs the restart. A value that is not allowed stops the service from starting, and the message names the key.

## Example

```toml
[records]
quiet_min = 45
handoff_expire_h = 24
import_agents = ["copy", "importer"]

[records.rule_scopes]
desk-a = ["all", "pm"]
code = ["all", "code"]
```

## Settings

### records.quiet_min
<!-- gem: config-key/flynnosd.records.quiet_min | 10e5b7bc28e72282 -->

Value: 1..10080 minutes, default 30: a session that wrote and was quiet this long gets one mechanical checkpoint

How many minutes a session must make no call before the service writes its one automatic checkpoint: a short note of what that session changed, the range of ledger markers it covers and what was left open. Default 30, from 1 to 10080. A session that only read never gets one. The service looks every 5 minutes, and ignores a session that has been quiet for more than 48 hours, so a restart does not write notes for old work. Raise it if checkpoints come in the middle of a pause; lower it to get the note sooner.

```toml
[records]
quiet_min = 45
```

### records.handoff_expire_h
<!-- gem: config-key/flynnosd.records.handoff_expire_h | 2654db17182ab589 -->

Value: 1..8760 hours, default 72: an open handoff older than this shows as expired

How many hours an open handoff stays offered. After that `brief` leaves it out. Nothing is deleted and the handoff keeps its record. Default 72, from 1 to 8760. Lower it if stale handoffs clutter a new session, raise it for work that waits over a long weekend.

```toml
[records]
handoff_expire_h = 24
```

### records.import_agents
<!-- gem: config-key/flynnosd.records.import_agents | b6e3347405eeb2c4 -->

Value: list of agent names, default copy and importer: the agents that may update imported legacy decisions

The agents that may bring in a newer copy of an imported old decision. Anyone else who tries to change an import's key or hash on a protected record is refused. Names are letters, digits, `.`, `_` and `-`, up to 48 characters, at most 32, no repeats, and not `remote-...` or `flynn`. Default `["copy", "importer"]`. Setting it replaces the list, so keep the names you still need. Change it only when the importer runs under another name.

```toml
[records]
import_agents = ["copy", "importer"]
```

### records.rule_scopes
<!-- gem: config-key/flynnosd.records.rule_scopes | fc92c3860a4c0930 -->

Value: table of principal = list of scopes (all, code, pm or PJ-n), default desk-a/desk-b/phone all+pm, code/hook/runner all+code

Which sets of rules each surface is served in `brief`. A table of agent name to a list of scopes: `all`, `code`, `pm`, or a project id such as `PJ-12`. Up to 8 scopes in a list, no repeats, at most 32 agents. An agent not in the table gets `["all"]`. The default gives `desk-a`, `desk-b` and `phone` both `all` and `pm`, and `code`, `hook` and `runner` both `all` and `code`.

When you write this table it replaces the whole default, not just the names you list. Name every surface that should get more than `all`.

```toml
[records.rule_scopes]
desk-a = ["all", "pm"]
code = ["all", "code"]
```

## See also

- [flynnosd.sextant](../settings/flynnosd.sextant.md): the sessions and the freshness gate these records belong to
- [flynnosd](../command/flynnosd.md): the service and its commands
