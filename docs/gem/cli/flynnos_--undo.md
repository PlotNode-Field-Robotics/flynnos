---
id: flynnos --undo
kind: cli
summary: flynnos flag --undo
spec_hash: 018f99bf20c9021a
---

# flynnos --undo

For `flynnos config migrate`: put flynnosd.toml back exactly as it was before the migration, and set flynnos.toml aside as `flynnos.toml.undone`. Nothing is deleted: the flynnosd.toml that was live is kept as `flynnosd.toml.prev`.

```
sudo flynnos config migrate --undo --why "back to the hand-edited file"
```
