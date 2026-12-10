---
id: procedure
kind: item-kind
summary: item kind `procedure`
spec_hash: 965f486553826dee
---

# procedure

A procedure (`PRC-n`) is one version of a skill every Claude follows: a `SKILL.md` in the Agent Skills format plus any reference files, each stored as a blob. It is a kind of instruction record (the `rule` type, Class 2): proposed until the owner confirms it, and served only when he has.

Fields: `name`* (the skill name: lowercase letters, digits, hyphens, at most 64), `version`* (1, 2, ...: one record per version), `files`* (the manifest: each `{path, sha256, size}`, one `SKILL.md` at the top and nowhere else, at most 256 KiB, at most 50 files; paths are compared without case and a file is never also a folder), `digest`* (`sha256:` and the manifest's digest, the content hash), `focus_on` (item kinds or `tag:<tag>` a brief focus names it for), `state` (proposed, live, retired), `confirmed_hash` (the digest the owner confirmed), `confirm_note`, `confirmed_by`, `proposed_by`, `retired_by`, `tags`.

Every file, whatever its name, is UTF-8 text of at most 1 MiB (no binary files: any blob can be read as text) with no hidden characters: every default-ignorable character (zero-width, bidi, tag, variation selectors, Hangul fillers), the rest of the format (Cf) characters, line and paragraph separators, private-use characters, noncharacters, control characters except tab and newline, and a carriage return that is not before a newline are refused (a byte-order mark is allowed as the very first character only), at `plan` and again on every serve. Unassigned code points are not checked. Front-matter keys are plain lowercase letters, digits and `-`. `metadata:` holds plain `key: value` lines (no flow map, no key twice); its direct child `flynnos-catalogue: desk`, `worker` or `desk worker` lists it in the skills menu that every key sees, and without it the procedure is a runbook, never listed (F-074, see `@skill`).

The digest is the SHA-256 of the canonical JSON of `{format: "procedure-manifest/2", name, version, focus_on, files}` (selectors sorted, files sorted by path): everything that freezes at confirm. Any changed byte, version or focus gives a new digest.

Examples:

- Propose (an agent): upload `SKILL.md`, then plan `{"op":"propose","name":"work-ticket","files":[{"path":"SKILL.md","sha256":"<hex>"}],"focus_on":["build"]}`.
- Read it first (the owner): `sudo flynnosd owner show PRC-3` prints the text, files, front-matter keys and digest.
- Confirm (the owner only): `sudo flynnosd owner confirm PRC-3 sha256:<digest>`; the digest is required.
- Read: `get {"ids":["@skill/work-ticket"]}`.

What holds on every write path (CLU): only the owner confirms, retires or writes `confirmed_hash` (`RC-001`, `RC-003`); the digest matches the files, a mismatch is refused (`RC-030`); every file is a recorded blob at its size (`RC-031`); a live or retired version never changes, by anyone, so a change is a new version (`RC-032`); one record per name and version (`RC-033`); `proposed_by` and `confirmed_by` say what the ledger says (`RC-034`); a version written by anyone but the owner is at most one past the highest of its name (`RC-035`); a live or retired version changes only by the owner, not even its note, tags or state, and he only retires a live one (`RC-036`). No ticket, comment or import changes a live one, and a retired one is never pulled back.

Why: one home for every procedure, so every Claude follows the same current one wherever it runs, and none goes live without Flynn's yes (F-061.1).
