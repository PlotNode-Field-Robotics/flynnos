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

- Each op's `op` in a call's `ops` must be on the list, and so must a `for_each`'s template op. Data inside an op (a link's `meta` or `anchor`) is never read as an op. Otherwise the call is refused with `not_permitted`, nothing is written, and the refusal is logged. So a door allowed `link` can never `close`, `update`, `move` or `void`.
- `apply` with a `plan_id` takes only a plan this same connection made with `plan`. Another agent's or session's plan cannot be pushed through the door, because only plans made through the door had their ops checked. After a conflict, plan again: the new `plan` call is checked like the first.
- Take care with `undo`: a door that lists it can reverse a close, reopen, update or unlink done earlier under the same agent name, not only its own.
- Inline `apply` ops (`{"ops": [...]}` with no plan) are checked the same way.
- It is refused without `plan` or `apply` in `--allow-tools`, and `--allow-tools` with `plan` or `apply` is refused without it. Every name must be a real op kind (the program lists them if one is not), and the flag may be given only once.
