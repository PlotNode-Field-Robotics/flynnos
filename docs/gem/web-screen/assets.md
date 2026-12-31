---
id: assets
kind: web-screen
summary: Your assets with picture, type, place and state, with search, filters and a sort
spec_hash: 9f5ae56d31df4a12
---

# assets

Address: `/assets`

Assets lists your asset records, such as equipment you own. Each row shows the first picture, the name, the type, make and model, the place it is in, and its id. A chip says when an asset is not confirmed, is ignored, or is not in service. It never shows sample rows.

## What you can do

- **Open it.** Choose Assets under More in the side menu, or use the shortcut `g a`.
- **Search.** Type a name, make, model, place or tag. Every word must match.
- **Filter.** By type, lifecycle, place (with the places inside it) and whether it is confirmed. Ignored assets show only when you choose Ignored.
- **Sort.** By name, last change, type or place.
- **Open an asset.** Press its row.
- **Confirm one.** Assets an agent entered are listed under Waiting for your confirm. Open one, press Check and confirm, pass Face ID or Touch ID to see its serial, plate and VIN, then press Confirm (a second touch). If something is wrong, press This is wrong and type the right value.
- **Confirm many at once.** Press Show serial, plate and VIN under Waiting for your confirm: one passkey check shows them for up to 25 assets. Tick the right ones, or press This is wrong and type the right value, then press Confirm: one more check confirms the ticked set. An asset that changed in between is left out and named.
- **Add one.** Press Add asset. Take or choose photos first, then give a name, type, place (or a new place), make, model, serial, dates, price and notes. A vehicle, trailer, battery or power asset also asks for its own fields.
- **Add many.** Press Save and add another: the type and place stay, the rest empties.

## Example

You open Assets to look for a charger, type `charger`, and press its row.

## When something goes wrong

- **The list cannot be read:** the screen says so and offers Try again.
- **Offline:** the list is not kept on the device. A list already on the open screen stays, marked out of date, and is read again when the connection is back. Otherwise the screen says "Cannot load your assets. Nothing is shown because nothing has been read." Nothing here changes anything, so nothing is queued to send later.
- **Very many assets:** at most 2000 are sent, the newest, and the screen says "Showing the newest 2000 of N". Search and filters only cover those. At most 500 places are listed, and the screen says when there are more.

## See also

- [All screens](../web-screen/more.md): every place in the Portal
- [Search](../web-screen/search.md): find tickets by words
- [asset](../item-kind/asset.md): the record kind this screen is for
