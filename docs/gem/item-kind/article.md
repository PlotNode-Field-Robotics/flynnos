---
id: article
kind: item-kind
summary: One thing the knowledge store knows, such as a manual, a how-to or the owner's own words, with its files and claims
spec_hash: 80fd0936ae7b3898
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
| `cover` | The attached picture shown as the cover in the landing and on the page, by file name, up to 200 characters. Without it, or when no picture of that name is attached, the first picture attached. In the Portal: Change picture, under the article's picture (pick one, add a new one, or go back to automatic), or open a picture, then Use as cover. |
| `pinned` | `true` makes the brief carry the article, so every agent reads it first. Only the owner sets it. |
| `favorite` | Starred by the owner |
| `reviewed` | The version Flynn last read (I've read it). Only he sets it, with `review_article`, and only to the version the article is at (rule `CDX-015`). |
| `extracted` | Text pulled out of its files so search can find it, up to 20 of `{blob, text}`. Set by ingest. |
| `label` | `words` only: `owner`, `owner_confirmed` or `relayed` (the default) |
| `file` | `words` only: the file name it was kept under, up to 120 characters. Unique among `words` articles (rule `CDX-013`). |
| `said_on` | `words` only: the day the words were said |
| `import_len` | `words` only: how many bytes its stored parts hold |
| `import_key`, `import_hash` | Set by an importer: where it found the text, and the sha256 of the bytes |

A claim is `{id, text, mark, applies, source, at}`. `text` (up to 1000 characters) and `mark` are required. `id` (`c1`, `c2`, ...) is the server's: every write numbers the claims it leaves, keeping the id each one had. A claim sent back with its id keeps it; one sent without an id takes the id of the claim with the same words; anything else gets the next number. Ids follow their claims when the list is reordered, come back with a rollback, and are never used twice on one article. A claim written before ids existed has none stored until the next write; reads show the ids that write will give in `claim_ids`. The mark says how sure it is: `source-says`, `flynn-saw`, `tested` or `disputed`. `applies` says which model, hardware revision and firmware it holds for. `source` says where it comes from, such as a page or a ticket. A file is not the knowledge: what it says, what Flynn saw, what was tested and what is in dispute are claims.

Only Flynn marks a claim `flynn-saw` (rule `CDX-014`): an agent that relays what he saw marks it `source-says` and names the source. An agent also cannot drop such a claim or change anything on it, including its `id`, `applies`, `source` and `at`. Add one claim with `add_claim`; `set.claims` replaces the whole list and warns `claims_dropped` when claims go.

Worked out on every read: `files` (versions of each file, up to 100 files and 20 older versions each), `links`, `touches`, `claim_ids` (only while some claim has no stored id), and the review state:

- `review`: `checked` when every change after the version Flynn last read was his own or only chose the `cover` (or he wrote every version), else `unchecked`. Find what waits for him with `find {"queries":[{"kinds":["article"],"filter":{"review":"unchecked"}}]}`.
- `review_detail`: `{state, v, note, read, by, read_at, since, agents}`. `read` is the version he read, `since` the first version someone else wrote after it, `agents` who wrote those. `note` says it in one line, like `unchecked since v:4 (desk-a); flynn last read v:2`.

A new file version is a link, not a version of the article, and does not change the review state.

## Words articles

A `words` article keeps what the owner said, word for word. Its text is stored as file parts, one more part for each appended section and never rewritten, so `body` stays empty. Agents cannot change this:

- Only the owner sets `body`, changes `file` or `type`, or voids a `words` article (rule `CDX-011`).
- Only the owner removes a stored part (rule `CDX-010`). `prune_files` refuses a `words` article.
- Only the owner writes the labels `owner` and `owner_confirmed` (rule `CDX-012`). An agent uses `relayed`.

## Other limits

- A tag that is not on the starter list or on another article is new, and a new tag needs a `reason` unless the owner adds it (rule `CDX-001`).
- Only the owner pins or unpins an article (rule `CDX-002`), with the Pin button on the article's page in the Portal and a passkey check. The brief and `get @codex` list each pinned article with who last changed its text (for a `words` article, its parts count), and clip the body to 1500 characters. When someone other than the owner changed the text after the pin, the row and the Portal say so (`changed_since_pin`), until the owner unpins and pins it again.
- A file attached again under the same name becomes a new version. A file of 1 MiB or more keeps only its last five versions, and `prune_files` removes the older ones. Smaller files keep every version.
- Rolling an article back restores its fields, not its files, its `cover` or the owner's marks. A file detached or pruned since stays gone.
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
- [review_article](../plan-op/review_article.md): Flynn's I've read it
- [prune_files](../plan-op/prune_files.md): remove old versions of large files
- [decision](../item-kind/decision.md): something that was decided
- [asset](../item-kind/asset.md): a thing you own, which articles can link to
