---
id: procedure
kind: item-kind
summary: One version of a skill that every Claude follows, stored as files and live only when the owner confirms it
spec_hash: 965f486553826dee
---

# procedure

A procedure (`PRC-n`) is one version of a skill that every Claude follows: a `SKILL.md` in the Agent Skills format, plus any reference files, each stored as a file blob. A change is a new version, never an edit. Like a rule, a procedure is proposed until the owner confirms it, and agents are served it only when he has. Use a `rule` for one short statement and an `instruction` for a section of a file such as `CLAUDE.md`.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. The skill name: lower-case letters, digits and hyphens, up to 64. |
| `version` | Required. 1, 2 and so on, up to 1,000,000. One record per version. |
| `files` | Required. The list of files, each `{path, sha256, size}`. There must be a `SKILL.md` at the top and nowhere else, at most 50 files, each path up to 200 characters. Paths are compared without regard to case, and a file is never also a folder. |
| `digest` | Required. `sha256:` and the digest of the manifest. It is the content hash. |
| `focus_on` | Up to 10 item kinds or `tag:<tag>` that a brief focus names it for |
| `state` | `proposed` (the default), `live` or `retired`. There is no `confirmed`: a procedure goes live on the owner's confirm. |
| `confirmed_hash` | The digest the owner confirmed. Only the owner writes it. |
| `confirm_note` | The owner's words of the yes, up to 500 characters. Only the owner writes it. |
| `confirmed_by` | Who confirmed, and the proof's session. The owner's. |
| `proposed_by` | The agent that proposed it. Set when it is made, and it never changes. |
| `retired_by` | The decision, or the newer version, that retired it |
| `tags` | Up to 20 short labels |

The digest is the SHA-256 of the canonical JSON of the format name, the name, the version, the focus selectors and the files. A changed byte, version or focus gives a new digest.

## The files

Every file is UTF-8 text of at most 1 MiB, and `SKILL.md` at most 256 KiB. No binary files. A file with a hidden character is refused, both when it is proposed and every time it is served. Hidden means zero-width and direction-control characters, tag and variation characters, other invisible format characters, line and paragraph separators, private-use characters, control characters other than tab and newline, and a carriage return that is not before a newline. A byte-order mark is allowed as the very first character only.

`SKILL.md` starts with front matter that has a `name` and a `description`. Its `metadata:` may hold `flynnos-catalogue: desk`, `worker` or `desk worker`, which lists the skill in the skills menu every key sees. Without it the procedure is a runbook: listed nowhere, loaded by its address.

## How it goes live

1. An agent uploads the files, then proposes with `propose`. FlynnOS looks up each file's size, works out the digest and takes the next version number. Proposing the same files again while that proposal is still waiting is refused.
2. The owner reads it: `sudo flynnosd owner show PRC-3` prints the text, the front matter and the digest.
3. The owner confirms: `sudo flynnosd owner confirm PRC-3 sha256:<digest>`. The digest is required, so he confirms what he read. A digest that does not match is refused.
4. The owner retires a live version with `retire`, naming a newer version of the same procedure (`PRC-n`) or a decision (`F-n`).

Read the current live version with `get {"ids":["@skill/work-ticket"]}`.

## What is refused

- Anyone but the owner confirming, retiring or writing `confirmed_hash` or `confirm_note` (rules `RC-001`, `RC-003`).
- A digest that does not match the files (rule `RC-030`), and a file that is not a recorded blob of the stated size (rule `RC-031`).
- A change to the content of a live or retired version, by anyone (rule `RC-032`). Any other change to one is the owner's alone, and he may only retire a live version (rule `RC-036`).
- Two records with the same name and version (rule `RC-033`).
- A version from a non-owner that is more than one past the highest of its name (rule `RC-035`).
- A `proposed_by` that is not the writer, or a `confirmed_by` that is not the owner's (rule `RC-034`).

## Example

```
{"op":"propose","kind":"procedure","name":"work-ticket","files":[{"path":"SKILL.md","sha256":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}],"focus_on":["build"]}
```

The `sha256` is the 64 hex digits that the upload gave back.

## See also

- [rule](../item-kind/rule.md): one short standing statement
- [instruction](../item-kind/instruction.md): a section of an instruction file
- [propose](../plan-op/propose.md): how an agent proposes a version
- [confirm](../plan-op/confirm.md): the owner's yes
- [retire](../plan-op/retire.md): take a version out of use
- [skill](../registry/skill.md): read a skill
