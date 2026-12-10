---
id: rules-current
kind: mcp-resource
summary: The rules this caller is served, with rules_v (read-only)
spec_hash: 0c7d78c5ea22ec3b
---

# rules-current

`flynn://rules/current`: the rules this caller is served, as JSON text: `rules_v` (the version of the list, changing only when a rule changes) and `rules` (safety rules first, then the rest, cut to the caller's scopes the way `brief` cuts them). It is the same list `brief` returns in its `rules` block, readable on its own, for example to check whether the `rules_v` you saw is still current.

Read-only. It needs the same scope as `brief`, and a narrow door that allows `brief` lets it through. Only confirmed rules appear; nothing a ticket or comment says can add to it.

Example: `resources/read {"uri":"flynn://rules/current"}` returns `{"rules_v":"r-770f5970","rules":[...]}`.

Why: the rules are the working agreement, so there should be one cheap, cacheable place to read them without asking for a whole brief.
