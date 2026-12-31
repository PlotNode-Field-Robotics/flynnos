---
id: instruction
kind: item-kind
summary: One section of an instruction file, kept word for word so a change is never silent
spec_hash: b9333cb5db15ab7f
---

# instruction

An instruction (`IN-n`) is one section of a file that steers agents (`RULES.md`, `STANDING-ORDERS.md`, `AGENTS.md` or `CLAUDE.md`), kept word for word. Making each section a record means a change to the instructions is never silent, and the file can be written back exactly. Use a `rule` for one short statement agents are held to. Instructions are never served in the brief: rules are.

An instruction is proposed until the owner confirms it, the same way a rule is.

## Fields

| Field | What goes in it |
|---|---|
| `file` | Required. One of `RULES.md`, `STANDING-ORDERS.md`, `AGENTS.md` or `CLAUDE.md`. |
| `code` | Required. The section's code, like `R5`, `P1`, `SO-1`, `AGENTS-9` or `head`, up to 16 characters. Unique within its file, and it never changes (rules `RC-020`, `RC-023`). |
| `md` | Required. The section word for word, heading included, up to 16,384 characters. |
| `file_pos` | The section's position in the file |
| `state` | `proposed` (the default), `confirmed`, `live` or `retired` |
| `goes_live` | `on_confirm` (the default) or `on_switch` |
| `confirmed_hash` | `c-` and 8 hex digits of the `file`, `code` and `md`. Only the owner writes it. |
| `confirm_note` | The owner's words of the yes, up to 500 characters. Only the owner writes it. |
| `label` | `owner`, `owner_confirmed` or `relayed` |
| `retired_by` | The decision that retired it, up to 40 characters |
| `import_key`, `import_hash` | Set by an importer: where it found the section, and the sha256 of the bytes |

The same rules as for a rule hold: only the owner confirms, retires, voids or closes it, edits to a confirmed one drop it back to `proposed`, and a retired one names the decision that retired it (rules `RC-001` to `RC-009`).

## Example

```
{"op":"create","kind":"instruction","fields":{"file":"RULES.md","code":"R1","md":"## R1\nNever commit a secret."}}
```

## See also

- [rule](../item-kind/rule.md): a short statement agents are held to
- [procedure](../item-kind/procedure.md): a skill agents follow
- [confirm](../plan-op/confirm.md): the owner's yes
- [retire](../plan-op/retire.md): take one out of use
