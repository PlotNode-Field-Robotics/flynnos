---
id: legacy_decision
kind: item-kind
summary: A decision from the older numbered series, kept exactly as it was written and not changed
spec_hash: 4acc0b14dc4f4e02
---

# legacy_decision

A legacy decision (`D-n`) is a decision from the older numbered series, kept exactly as written. It is history, so it is stored word for word and not reshaped. Use a `decision` for anything decided now.

It shows padded to three digits, such as `D-084`. `D-84` finds the same one, and so does `D-084`.

## Fields

| Field | What goes in it |
|---|---|
| `title` | Required. The decision's title, up to 200 characters. |
| `decided_at` | When it was decided, a date or a date with a time and offset |
| `when_text` | The time as written, up to 40 characters, when it is not a proper date |
| `who` | Who decided, up to 40 characters |
| `heading` | The heading line as written, up to 300 characters |
| `md` | The section as written, in Markdown, up to 65,536 characters |
| `group_of` | A decision that is a member of a grouped heading points at the first one, like `D-12` |
| `addenda` | Later notes, up to 10, each `{at, title, body}` with `title` and `body` required, and optionally `pos` and `heading` |
| `file_pos` | The position in the source file |
| `import_key`, `import_hash` | Set by an importer: where it found the section, and the sha256 of the bytes it imported |

## Never changed

Only an importer (or the owner) writes a legacy decision, and it is never changed after it is written (rule `RC-014`). The owner may void one that no import brought in. The one exception is an importer bringing in a newer copy of the same section: the record already has an `import_key`, and the change carries a new `import_hash`. Any other edit is refused. A correction is a new `decision` that supersedes it.

## Example

```
{"op":"create","kind":"legacy_decision","fields":{"title":"Old choice","heading":"D-001: Old choice","md":"We chose the shed."}}
```

## See also

- [decision](../item-kind/decision.md): a decision made now, with the exact words kept apart
- [rule](../item-kind/rule.md): standing statements that cite decisions
