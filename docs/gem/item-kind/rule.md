---
id: rule
kind: item-kind
summary: One short standing statement that agents must follow, proposed by an agent and live only when the owner confirms it
spec_hash: 5f9774c9260230d3
---

# rule

A rule (`RL-n`) is one short standing statement that agents follow, such as "never commit a secret". An agent can propose a rule, but it stays `proposed` and agents are not held to it until the owner confirms it. Use a `decision` to record why something was decided, an `instruction` for a section of a file such as `CLAUDE.md`, and a `procedure` for a whole skill.

## Fields

| Field | What goes in it |
|---|---|
| `code` | Required. Like `RULE-S-01`, up to 16 characters. Unique among rules, and it never changes (rules `RC-020`, `RC-023`). |
| `group` | Required. One of `W`, `D`, `C`, `S`, `H`, `A` or `T`. |
| `text` | Required. The rule, one short statement, up to 300 characters. |
| `strength` | Required. `safety`, `must` or `should`. |
| `scope` | Required. Who it applies to: `all`, `code`, `pm`, or the id of a live project such as `PJ-1` (rule `RC-021`). |
| `decisions` | Required. The decisions it comes from, up to 10 ids. The first is its source. |
| `sources` | The raw source text, up to 300 characters |
| `review_on` | A date to review it. A safety rule never has one (rule `RC-022`). |
| `gotcha` | `true` for a trap that was fallen into once |
| `prevented` | How many times it stopped a mistake. `count_prevented` adds one. |
| `state` | `proposed` (the default), `confirmed`, `live` or `retired` |
| `goes_live` | `on_confirm` (the default) or `on_switch`. See below. |
| `confirmed_hash` | `c-` and 8 hex digits of the content: `code`, `text`, `strength`, `scope` and, when it has one, `applies_to`. Only the owner writes it. |
| `confirm_note` | The owner's words of the yes, quoted, up to 500 characters. Only the owner writes it. |
| `label` | Who stands behind the words: `owner`, `owner_confirmed` or `relayed` |
| `retired_by` | The decision that retired it, or the live rule that replaced it, up to 40 characters |
| `import_key`, `import_hash` | Set by an importer |
| `applies_to` | Where the rule applies: up to 10 entries of at most 80 characters. Each is `op:<op>`, `kind:<kind>`, `field:<name>` or `tag:<tag>`, or several joined by `+`, such as `op:close+kind:build`. All parts of an entry must match; any one entry is enough. |

## How a rule goes live

1. An agent creates the rule. It is `proposed`.
2. The owner confirms it with `confirm`. The rule gets a `confirmed_hash` of its `code`, `text`, `strength`, `scope` and `applies_to` (when set), and a `confirm_note` if given (with none given, an older note is taken off). It becomes `live`, or `confirmed` when `goes_live` is `on_switch`.
3. A `confirmed` rule waits until the owner or an agent runs `switch_live` with a `reason`. The owner already said yes, so no owner is needed.
4. The owner retires a live rule with `retire`, naming the decision in `by`, like `F-069.3`.

The brief serves a rule only when it is `live`, not voided or closed, its `confirmed_hash` matches its current content, and the owner wrote that hash. Edit a live rule and it drops out of the brief at once.

## What is refused

- Anyone but the owner making a rule `confirmed`, `live` or `retired`, or writing `confirmed_hash` or `confirm_note` (rules `RC-001`, `RC-003`).
- A non-owner edit of a confirmed or live rule's `code`, `text`, `strength`, `scope`, `decisions`, `goes_live` or `applies_to` unless the same change sets it back to `proposed` (rule `RC-002`). A safety rule that is confirmed or live changes only by the owner (rule `RC-007`).
- A non-owner voiding, closing or retyping a rule that is not `proposed` (rule `RC-008`).
- A retired rule with no `retired_by` (rule `RC-005`).
- Anyone but the owner writing the labels `owner` and `owner_confirmed` (rule `RC-012`).

## Example

```
{"op":"create","kind":"rule","fields":{"code":"RULE-S-99","group":"S","text":"Never print a key","strength":"safety","scope":"all","decisions":["F-001"]}}
```

Then the owner confirms it at the version he read: `sudo flynnosd owner confirm RL-4 v:1`, or in an ops file `{"op":"confirm","id":"RL-4","expected_version":"v:1","note":"yes, always"}`.

## See also

- [decision](../item-kind/decision.md): where a rule comes from
- [instruction](../item-kind/instruction.md): a section of an instruction file
- [procedure](../item-kind/procedure.md): a skill agents follow
- [confirm](../plan-op/confirm.md): the owner's yes
- [retire](../plan-op/retire.md): the owner takes a rule out of use
- [switch_live](../plan-op/switch_live.md): make a confirmed rule live
- [count_prevented](../plan-op/count_prevented.md): note that a rule stopped a mistake
