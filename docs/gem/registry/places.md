---
id: @places
kind: registry
summary: Every place, with how many assets are there now
spec_hash: 6164153d26a80b10
---

# @places

The short shared list of places (a garage, a shed, a rack) and how many assets sit in each one now. Read it to find a place id before you locate an asset.

## What comes back

`get {"ids":["@places"]}` gives:

- `count` and `places`: one row each with `id`, `name`, `assets` (how many assets are there now, by the location rule), `type` and `parent` when set.
- `types`: the allowed place types.
- `add` and `locate`: ready-made ops to create a place and to say where an asset is.

## Example

```
get {"ids": ["@places"]}
```

## See also

- [locate](../plan-op/locate.md): say where an asset is
- [record_location](../plan-op/record_location.md): record a location reading
- [meters](../registry/meters.md): the other asset list
