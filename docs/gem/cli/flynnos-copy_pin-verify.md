---
id: flynnos-copy pin-verify
kind: cli
summary: flynnos-copy pin-verify DIR
spec_hash: a904441a9c69ade3
---

# flynnos-copy pin-verify

`flynnos-copy pin-verify` checks a worker clone's pinned procedures before the worker starts. A clone agreeing with itself proves nothing (whoever can edit a file can edit the pin file too), so it also checks the digests against something outside the clone, and refuses to run without one:

- `--expect name=sha256:<hex>` (repeat it, or set `FLYNNOS_PIN_EXPECT="name=digest,name=digest"` in the launcher): exactly these procedures at exactly these digests;
- a door after `--`: each pinned digest is one the owner confirmed (`get @skill/<name>@<digest>`).

Then every check runs: the pin file is `procedure-pin/1` and pins at least one procedure; `.claude`, the skills folder, the pin file and every pinned file are real files, not links; every file is there at its sha256 and size and passes the server's file checks (UTF-8 text, no hidden characters, `SKILL.md` against the Agent Skills format and the name); each digest is what its manifest gives; no file is in a pinned folder that the manifest does not name; and no other skill folder is in `.claude/skills` (a worker would load it).

```sh
flynnos-copy pin-verify ~/work/clone --expect work-ticket=sha256:<hex> && claude -p "work FT-12"
flynnos-copy pin-verify ~/work/clone -- ssh arcade-runner
```

It prints `{"verified":[{name,version,digest}]}` and exits 0 when every check passes, or prints every problem on stderr and exits 1 (2 usage).

Why: a worker's procedures are only as good as the copy on disk; this makes a changed copy fail loudly instead of being followed (orientation Stage 4).
