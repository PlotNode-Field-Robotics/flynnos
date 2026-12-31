---
id: add_asset
kind: plan-op
summary: Add an asset with its ids, place, meters, photos and links in one op
spec_hash: aee45d8f010477f7
---

# add_asset

Adds a new asset and what belongs to it in one op. It stands for the ops an agent would send one by one (a `create`, then `add_meter`, `record_meter`, `locate`, `attach` and `link`), so each part is checked the same way, and all of it lands or none of it does.

The new asset is **unreviewed** (`confirm: unconfirmed`). `add_asset` never confirms it and asks no proof of the owner when it adds it. It stays unreviewed until Flynn confirms it with Face ID or Touch ID, or another agent does under rule `AS-002` (see [confirm](../plan-op/confirm.md)).

## What it needs

- `fields`: the asset's fields, `name` at least; see [asset](../item-kind/asset.md). A field given beside `fields` is taken too.
- `ids`: ids in other systems (`mac`, `vin`, ...); the same thing as `fields.external_ids`.
- `parent`: the asset it is inside.
- `place`: where it is, like `PL-2`.
- `meters`: a list of `{name, unit, kind}`; with `value` (and `at`, `note` if wanted) its first reading is recorded too.
- `photos`: a list of blob ids from upload, or `{blob, filename, caption}`.
- `links`: a list of `{type, to}` or `{type, from}`; the new asset is the end left out.
- `as`: a handle like `$tv`, so later ops of the plan can name the asset.

`confirm`, `review`, `checked` and `import` are refused.

## What comes back

The plan warns `waits_for_confirm`. After `apply`, the same warning names the new id, with the page's `url` when the Portal has an address.

## When it fails

A problem names the part as it was sent, like `/ops/0/fields/serial` or `/ops/0/meters/1/unit`.

- `not_permitted`: a review field, which `add_asset` does not set.
- `invalid_argument`: a part of the wrong shape, or a link that names both ends or neither.
- `not_found`: `place`, or the other end of a link, is not there.

## Example

The whole call. `apply` takes `add_asset` with no plan (only `add_asset` ops in the call). Upload the photo first to get its blob id. Sent again with the same `idempotency_key`, it answers with the same asset and adds no second one.

```json
{"ops":[{"op":"add_asset",
  "fields":{"name":"Test trailer","type":"trailer","vin":"TEST0000000000000"},
  "place":"PL-1",
  "meters":[{"name":"odometer","unit":"mi","kind":"counter","value":12}],
  "photos":[{"blob":"blob:sha256:0000000000000000000000000000000000000000000000000000000000000000","filename":"trailer.jpg"}],
  "links":[{"type":"about","from":"FT-1"},{"type":"relates","to":"CDX-1"}]}],
 "idempotency_key":"k-add-test-trailer-1"}
```

## See also

- [confirm](../plan-op/confirm.md): who may confirm an asset
- [import_asset](../plan-op/import_asset.md): an asset an importer found
