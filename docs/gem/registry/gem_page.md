---
id: @gem/page
kind: registry
summary: One GEM page or section, read by its kind and slug
spec_hash: 7c98252d07d5eb7e
---

# @gem/page

Reads one manual page, or one section of a page, by `@gem/<kind>/<slug>`. Find the kind and slug in the [gem](../registry/gem.md) list.

## What comes back

The page has `kind`, `slug`, `id`, `summary`, `spec_hash`, `stub`, `body` (the Markdown under the front matter) and `truncated`. A body past 64 KiB is cut and `truncated` is true. A page lists its parts in `sections` (each `page` and `title`).

A section has its own name: `@gem/status/bug.fixing` gives a few lines, not the whole `bug` page. Its row names the page it sits in as `part_of`.

Ask for up to 50 per call. What does not fit in `max_bytes` comes back in `omitted_ids`: ask for those again. An unknown page is listed under `not_found`.

## Example

```
get {"ids": ["@gem/mcp-tool/get", "@gem/status/bug.fixing"]}
get {"ids": ["@gem/mcp-tool/get"], "fields": ["summary"]}
```

## See also

- [gem](../registry/gem.md): the list of pages
- [get](../mcp-tool/get.md): `fields` and `max_bytes`
