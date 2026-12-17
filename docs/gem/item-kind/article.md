---
id: article
kind: item-kind
summary: One thing the knowledge store knows, such as a manual, a how-to or the owner's own words, with its files and claims
spec_hash: 34bcc4984c91399b
---

# article

An article (`CDX-n`) is one thing the knowledge store (the Codex) knows: a manual, a job, a how-to, a reference, a note, a file with its story, or `words` (the owner's own words, kept word for word). Every stored file belongs to an article, as an attachment link from it. Use an article when you want to keep knowledge to look up later. Use a `decision` for something decided, and an `asset` for a thing you own.

## Fields

| Field | What goes in it |
|---|---|
| `title` | Required. What it is called, up to 160 characters. |
| `type` | `manual`, `job`, `how-to`, `reference`, `note` (the default), `file` or `words` |
| `area` | Where it files in the index: `area` or `area.sub`, up to three parts of lower-case letters, digits and hyphens, like `solar.eg4` |
| `why` | Why it is stored, up to 400 characters |
| `body` | The article, in Markdown, up to 65,536 characters |
| `notes` | Side notes, in Markdown, up to 16,384 characters |
| `tags` | Up to 20 short labels. A new one needs a reason (see below). |
| `need` | What you will need, such as a cable or a laptop: up to 30 texts of at most 200 characters |
| `applies` | What the whole article applies to: `{model, hw_rev, firmware}`, each up to 80, 40 and 40 characters |
| `claims` | What is claimed, up to 100. See below. |
| `pinned` | `true` makes the brief carry the article, so every agent reads it first. Only the owner sets it. |
| `favorite` | Starred by the owner |
| `extracted` | Text pulled out of its files so search can find it, up to 20 of `{blob, text}`. Set by ingest. |
| `label` | `words` only: `owner`, `owner_confirmed` or `relayed` (the default) |
| `file` | `words` only: the file name it was kept under, up to 120 characters. Unique among `words` articles (rule `CDX-013`). |
| `said_on` | `words` only: the day the words were said |
| `import_len` | `words` only: how many bytes its stored parts hold |
| `import_key`, `import_hash` | Set by an importer: where it found the text, and the sha256 of the bytes |

A claim is `{text, mark, applies, source, at}`. `text` (up to 1000 characters) and `mark` are required. The mark says how sure it is: `source-says`, `flynn-saw`, `tested` or `disputed`. `applies` says which model, hardware revision and firmware it holds for. `source` says where it comes from, such as a page or a ticket. A file is not the knowledge: what it says, what Flynn saw, what was tested and what is in dispute are claims.

Only Flynn marks a claim `flynn-saw` (rule `CDX-014`): an agent that relays what he saw marks it `source-says` and names the source. Add one claim with `add_claim`; `set.claims` replaces the whole list and warns `claims_dropped` when claims go.

Worked out on every read: `files` (versions of each file, up to 100 files and 20 older versions each), `links` and `touches`.

## Words articles

A `words` article keeps what the owner said, word for word. Its text is stored as file parts, one more part for each appended section and never rewritten, so `body` stays empty. Agents cannot change this:

- Only the owner sets `body`, changes `file` or `type`, or voids a `words` article (rule `CDX-011`).
- Only the owner removes a stored part (rule `CDX-010`). `prune_files` refuses a `words` article.
- Only the owner writes the labels `owner` and `owner_confirmed` (rule `CDX-012`). An agent uses `relayed`.

## Other limits

- A tag that is not on the starter list or on another article is new, and a new tag needs a `reason` unless the owner adds it (rule `CDX-001`).
- Only the owner pins or unpins an article (rule `CDX-002`). The brief lists each pinned article with who last changed it, and clips the body to 1500 characters.
- A file attached again under the same name becomes a new version. A file of 1 MiB or more keeps only its last five versions, and `prune_files` removes the older ones. Smaller files keep every version.
- Rolling an article back restores its fields, not its files. A file detached or pruned since stays gone.
- Text extracted from a file is searchable only while the file is attached.
- A file that no article holds shows as waiting in the landing and the brief, and is freed later. A file always comes with an article.
- Search takes at most 300 characters and 12 words.

## Example

One call writes a whole article, all or nothing. `as` names the new article for the ops after it, and the file must have been uploaded first:

```
{"op":"create","kind":"article","as":"$a","fields":{"title":"EG4 inverter manual","type":"manual","area":"solar.eg4"},"links":[{"type":"relates","to":"AS-12"}]}
{"op":"attach","id":"$a","blob":"blob:sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08","filename":"manual.pdf"}
```

Go back to an earlier version with `{"op":"rollback_article","id":"CDX-3","to":2,"expected_version":"v:5"}`. Update an article with `expected_version`.

## See also

- [codex](../registry/codex.md): the landing page of the knowledge store
- [codex_search](../registry/codex_search.md): search the articles
- [attach](../plan-op/attach.md): put a file on an article
- [rollback_article](../plan-op/rollback_article.md): go back to an earlier version
- [prune_files](../plan-op/prune_files.md): remove old versions of large files
- [decision](../item-kind/decision.md): something that was decided
- [asset](../item-kind/asset.md): a thing you own, which articles can link to
