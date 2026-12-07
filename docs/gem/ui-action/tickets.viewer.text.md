---
id: tickets.viewer.text
kind: ui-action
summary: A PDF: its text or its pictures (action tickets.viewer.text)
group: open
spec_hash: a905bc23f08d4577
---

# tickets.viewer.text

Switches a PDF between its text and its page pictures. A PDF opens as its text (extracted by pdfium in the jailed worker, every page): the pictures are still coarse half-block cells until PORTAL draws real images (FT-79). A page with no text (a scan) says so; `t` then shows its picture.

Example: `t` on a wiring diagram to see the page as a picture; `t` again for the text.

Why: Text reads better than a coarse picture, and is what search looks in.
