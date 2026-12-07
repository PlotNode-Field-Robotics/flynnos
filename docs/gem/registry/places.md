---
id: @places
kind: registry
summary: `get` registry @places
spec_hash: 6164153d26a80b10
---

# @places

`get @places` lists every place: id, name, type, parent, and how many assets are there now (by the location rule).

`get {"ids":["@places"]}` gives `{count, places:[{id, name, type, parent, assets}], types, add, locate}`.

Why: places are a short shared list; reading them in one call is cheaper than a find, and the counts answer "what is in the garage".
