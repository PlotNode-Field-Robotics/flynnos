---
id: tickets.viewer.save
kind: ui-action
summary: Editor: save a new version (action tickets.viewer.save)
group: change
spec_hash: f9af9d265a7e01cd
---

# tickets.viewer.save

In the editor: saves the text as a new version of the attachment. PORTAL uploads it and makes one plan/apply `revise`, tagged with the version you started from: if someone else saved first it is refused and nothing is overwritten. The old version stays in the ticket's history (undo restores it).

Example: `ctrl-s`; the window says "saved as a new version".

Why: Same typed edit for Flynn and Claude, no approval wait, and nothing is ever lost.
