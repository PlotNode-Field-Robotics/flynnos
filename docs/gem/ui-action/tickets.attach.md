---
id: tickets.attach
kind: ui-action
summary: Attach a file (needs the viewer) (action tickets.attach)
group: create
spec_hash: 1f90290f6a43e9aa
---

# tickets.attach

Attaches a file from this Mac to the ticket: a small dialog asks for its path (`~` is your home folder) and `tab` completes it like a shell, one folder at a time. `enter` uploads the file and attaches it in one go (an `upload`, then plan/apply `attach`); errors stay in the dialog. Files up to 1 MiB for now (what `upload` takes inline over MCP).

Example: `a`, type `~/Doc`, `tab`, `manuals/inv`, `tab`, pick the name, `enter`: "attached inverter-manual.pdf to FT-12", and it is listed under ATTACHMENTS (`o` opens it in the viewer).

Why: manuals, photos and notes belong with the ticket, and there is no file picker in a keyboard-first window.
