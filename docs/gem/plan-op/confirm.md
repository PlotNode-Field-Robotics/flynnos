---
id: confirm
kind: plan-op
summary: Make an asset, rule, instruction or procedure count (assets and records)
spec_hash: 70c1245aa3c4ce70
---

# confirm

Confirms a thing that was only suggested. Two plugins register this name, so what it does depends on the record: an asset, or a rule, instruction or procedure.

## What it needs

- `id`: the record, like `AS-12`, `RL-12` or `PRC-3`.
- `expected_version`: optional; the current version is used when left out. From `flynnosd owner` (its `apply` file) a rule or instruction needs it: the version you read.
- `note`: optional, 1 to 500 characters. Only for a rule, instruction or procedure.
- `digest`: only for a procedure, and then required: the digest you read, from `sudo flynnosd owner show PRC-3`.

## What comes back

An `update`:

- **Asset:** `confirm` becomes `confirmed`, so it shows in plain reads. Owner or agent. An agent may confirm only an asset whose assessment is 0.9 or more, written by the owner, an agent or a person (`AS-002`); a connector never can (`AS-007`). An asset added in the Portal by the signed-in person is confirmed as it is made and needs no `confirm`.
- **Rule or instruction:** owner only. A proposed record becomes `live` (`confirmed` when it goes live at the switch), gets `confirmed_hash` of its content and the label `owner_confirmed` (`owner` if it had that label). `note` is kept as `confirm_note`; with no `note`, an older `confirm_note` is taken off, for a procedure too.
- **Procedure:** owner only. A proposed version becomes `live` with `confirmed_hash` set to its digest and `confirmed_by` set to who confirmed. The digest covers name, version, focus and files. A live version never changes (`RC-032`): a change is a new version.

## When it fails

- `not_permitted`: an agent confirming a rule, instruction or procedure, or an asset below 0.9 (`AS-002`).
- `illegal_state`: a rule, instruction or procedure that is not `proposed`; an asset that is confirmed already; or a procedure whose files do not match its digest.
- `invalid_argument`: `digest` sent for a rule or instruction, or a bad `note`, or an unknown property. For a procedure with no `digest`, the reply says to read it first.
- `conflict`: the `digest` named is not the procedure's digest, or the `expected_version` sent for a rule or instruction is not its current one (any change since, even a tag). Read the record again.
- `not_found`: `id` is not a live asset, rule, instruction or procedure. An id made in the same plan (`$handle`) is refused for records.

## In the Portal, with your passkey

`confirm` is one of the few ops a passkey check runs as you. One check runs one op, with one exception (your yes, 2026-12-30): a list of 2 to 25 `confirm` ops on assets, each naming the version shown in `expected_version`, each asset once. A list with anything else in it, or a 26th op, is refused before the passkey prompt. Assets that changed before the check are left out and named. If one changes between the check and the write, the whole list is refused and nothing is written.

## Example

```json
{"op":"confirm","id":"PRC-3","digest":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}
```

## See also

- [assess](../plan-op/assess.md): give an asset a confidence first
- [propose](../plan-op/propose.md): suggest a procedure
- [retire](../plan-op/retire.md): take a confirmed record out of use
- [switch_live](../plan-op/switch_live.md): the second step for `on_switch` records
