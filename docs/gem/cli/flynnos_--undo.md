---
id: flynnos --undo
kind: cli
summary: flynnos flag --undo
spec_hash: 5b464894393f6753
---

# flynnos --undo

For `flynnos config migrate`: put flynnosd.toml back exactly as it was before the migration, and set flynnos.toml aside as `flynnos.toml.undone`. Nothing is deleted: the flynnosd.toml that was live is kept as `flynnosd.toml.prev`.

```
sudo flynnos config migrate --undo --why "back to the hand-edited file"
```

With `--dry-run` it only says what it would do, after making every check, and changes nothing. When it is done it reminds you that flynnosd is still running the old setup and may need a restart.
