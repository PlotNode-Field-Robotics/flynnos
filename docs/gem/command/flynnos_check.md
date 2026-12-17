---
id: flynnos check
kind: command
summary: Look at flynnos.toml, at the files it would generate, and at the history of past changes, without changing anything
spec_hash: 69b29745a6c4944d
---

# flynnos check

These are the commands that only look. Use them before a change, to be sure `flynnos.toml` is accepted and to see the files it produces, and after a change, to see what was applied and when. None of them writes a file.

The usual order is `flynnos check`, then `flynnos show` for a machine, then the preview of [flynnos apply](../command/flynnos_apply.md). `flynnos gen list` and `flynnos gen show` are for reading history, for example to pick the number for a rollback.

## Commands

### flynnos check
<!-- gem: cli/flynnos check | ab70725db074a45c -->

Use: `flynnos check`

Checks `flynnos.toml` for every machine it declares (or the base alone if it declares none) against the same code that will read the generated files, so a mistake is found before anything is written.

Changes: nothing, it only looks.

A typo, an unknown key, a wrong type or a value that looks like a secret is refused with its place in the file. On success it prints `flynnos.toml is fine` and exits 0. On a refusal it prints the reason and exits 1. `flynnos apply` runs the same check again before it writes.

```
flynnos check
flynnos check --config ./try/flynnos.toml
```

### flynnos show
<!-- gem: cli/flynnos show | f1756a148f1e9bbe -->

Use: `flynnos show [--machine NAME]`

Prints the files `flynnos.toml` generates for one machine, after that machine's overrides are merged in. Use it to see the final answer without writing anything.

Changes: nothing, it only looks.

Each file is printed after a line `# --- NAME.toml ---` and starts with a comment that says it was generated and should not be edited by hand. A machine name that the file does not declare is refused (see `--machine` on the [flynnos](../command/flynnos.md) page). A machine whose `runs` list leaves out a file does not print that file.

```
flynnos show --machine arcade
```

### flynnos gen list
<!-- gem: cli/flynnos gen list | 591556e12e8081cc -->

Use: `flynnos gen list`

Lists every generation, the numbered records of past changes, oldest first: number, time (UTC), kind, machine, who and why.

Changes: nothing, it only looks.

The kind is `apply`, `adopt` (the first record of a setup that was already in place), `rollback`, or `revert` (a `--try` that went back). The generation now in force ends with `(current)`, and one you kept after a `--try` ends with `(kept)`. A reason that starts with `UNRECORDED:` was made without the ledger record. It reads the state folder, so `--state-dir` changes which history you see.

```
flynnos gen list
```

### flynnos gen show
<!-- gem: cli/flynnos gen show | 1e3658e5cafe9c42 -->

Use: `flynnos gen show N`

Shows one generation in full: its time, kind, machine, who and why, the generation it came after (`parent`), which one it restored (`rollback_of`), its plan hash, and the exact text of each file it wrote.

Changes: nothing, it only looks.

Use it to see what a `flynnos rollback N` would put back. A number that is not a whole number is refused with exit 2, and a number with no generation is refused with exit 1.

```
flynnos gen show 3
```

## See also

- [flynnos apply](../command/flynnos_apply.md): make the change, try it, or go back
- [flynnos](../command/flynnos.md): the options that choose the file, the machine and the history folder
