---
id: flynnos-copy pin-verify
kind: cli
summary: flynnos-copy pin-verify DIR
spec_hash: 19a6bc648dd2d80a
---

# flynnos-copy pin-verify

`flynnos-copy pin-verify` checks a pinned copy of the procedures offline, with no door: the pin file is `procedure-pin/1`; every file it names is there (not a link) with its sha256 and size and passes the server's file checks; `SKILL.md` matches the Agent Skills format and the procedure's name; each digest is what its manifest gives; and no file is there that the manifest does not name.

```sh
flynnos-copy pin-verify ~/work/clone && claude -p "work FT-12"
```

It prints `{"verified":[{name,version,digest}]}` and exits 0 when every check passes, or prints every problem on stderr and exits 1 (2 usage). A worker runs it before it starts, so an edited or planted file stops the run.

Why: a worker's procedures are only as good as the copy on disk; this makes a changed copy fail loudly instead of being followed (orientation Stage 4).
