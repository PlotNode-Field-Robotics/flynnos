---
id: @gem
kind: registry
summary: The list of every GEM page and section this FlynnOS has
spec_hash: 86716714525b90cd
---

# @gem

The list of every manual page (GEM) this FlynnOS knows, so you can find the one you need. The pages are files built into the program, so what is served always matches this exact code. Nothing is looked up in the ledger.

## What comes back

`get {"ids":["@gem"]}` gives `count`, `sections` (how many rows are sections), `stubs` (placeholders not yet written), `kinds` (a count per kind), `pages` and `next`. Each row has `kind`, `slug`, `id`, `summary` and `stub`. A section is a small part written inside a bigger page, such as one status; its row has `part_of`, the page it sits in.

Ask for `fields: ["favourites"]` and the answer is only `favourites`: the pages Flynn starred, each as `kind/slug`, sorted. It is what the terminal reader uses for its front page, and it needs only `get`.

The list is large. A call with a small `max_bytes` may come back `truncated`: raise it, for example to 200000. It needs only read access.

## Example

```
get {"ids": ["@gem"], "max_bytes": 200000}
```

## See also

- [gem page](../registry/gem_page.md): read one page
- [get](../mcp-tool/get.md): `max_bytes`
