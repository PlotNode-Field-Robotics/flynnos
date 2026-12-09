---
id: flynnos-mcp --allow-ops
kind: cli
summary: flynnos-mcp flag --allow-ops LIST
spec_hash: 9b149f48b1b97887
---

# flynnos-mcp --allow-ops

With `plan` or `apply` in [`--allow-tools`](flynnos-mcp_--allow-tools.md), this lists the only op kinds those calls may carry (comma-separated, for example `link` or `link,comment`).

```
--allow-tools brief,get,comment,plan,apply --allow-ops link
```

- Every `op` anywhere in a call's `ops` must be on the list, including ops nested in another op such as a `for_each` template. Otherwise the call is refused with `not_permitted`, nothing is written, and the refusal is logged. So a door allowed `link` can never `close`, `update`, `move` or `void`.
- `apply` with a `plan_id` takes only a plan this same connection made, or the re-plan that a conflict handed back to it. Another agent's or session's plan cannot be pushed through the door, because only plans made through the door had their ops checked.
- Inline `apply` ops (`{"ops": [...]}` with no plan) are checked the same way.
- It is refused without `plan` or `apply` in `--allow-tools`, and `--allow-tools` with `plan` or `apply` is refused without it. Op names are lower-case letters and `_`; a name that is not a real op simply never matches.
