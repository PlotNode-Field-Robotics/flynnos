---
id: review
kind: web-screen
summary: One stack of guesses and proposals that nobody has checked yet, where you confirm, reject or ask about one card at a time
spec_hash: 237140c54fd66b7f
---

# review

Address: `/review`

Review is a short stack of things an agent guessed or proposed and nobody has verified. Today these are unconfirmed assets, such as one an agent imported or guessed at. Routine agent writes never come here. Nothing here counts as waiting on you: a thing may stay unconfirmed. You see one card at a time and decide. Open it from Review under More in the side menu, or press `g r`.

## What you can do

- **Read the card.** It shows the title, "Not confirmed", the kind and id, a few plain facts, a short note, who proposed it, and how sure the assessment was and why ("Nobody has assessed how sure this is." if no one did). A line above says how many are not confirmed yet. The most sure come first, and the ones you asked about go last.
- **Open the record.** The id on the card is a link to it.
- **Confirm.** Swipe right, press Confirm, or press the right arrow or `y`. It says the thing is real and its details are right. The ledger takes it only for a guess assessed at 90% or more, or from the owner. If it refuses, the page says so and keeps the card.
- **Reject.** Swipe left, press Reject, or press the left arrow or `n`. It says this is not something to track. It stays stored but out of plain reads.
- **Ask.** Swipe up, press Ask, or press the up arrow or `a`. It leaves a question on the item and sends the card to the end of the stack marked "Asked, waiting for an answer".
- **Add a note.** The box under the card is optional. It is the reason if you reject, or the question if you ask.
- **Undo.** After a confirm or a reject, Undo (or `u`) puts it back for a little under 15 minutes. An ask has no undo.

A short drag springs back and decides nothing. Every swipe has a button of the same name.

## Example

The stack says "2 not confirmed yet". The card is a charger an agent proposed, "Not confirmed", assessed 95% sure because its label matched. You swipe right. "Confirmed" shows with Undo, and the next card comes up. You then reject the other one with the note "Already tracked".

## When something goes wrong

- **Offline or no answer:** the page says "Cannot load the stack" with Try again. A decision that cannot reach the server says "Cannot reach the server. Nothing changed." and the card stays.
- **It changed since you looked:** "It changed since you looked, so nothing was done. Showing the latest."
- **An empty stack:** "Nothing to review" means there are no guesses or proposals.

## See also

- [Item](../web-screen/item.md): open the record behind a card
- [asset](../item-kind/asset.md): what a card is today
- [confirm](../plan-op/confirm.md): the change Confirm makes
- [ignore](../plan-op/ignore.md): the change Reject makes
