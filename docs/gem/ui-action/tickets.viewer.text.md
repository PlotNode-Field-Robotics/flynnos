---
id: tickets.viewer.text
kind: ui-action
summary: A PDF: its text or its pictures (action tickets.viewer.text)
group: open
spec_hash: a905bc23f08d4577
---

# tickets.viewer.text

Switches a PDF between its page pictures and its text (extracted by pdfium in the jailed worker). Where pages cannot be rendered on this box, the text is what is shown.

Example: `t` on a datasheet to read or copy the text instead of the picture.

Why: Text reads better than a coarse picture, and is what search looks in.
