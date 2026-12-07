---
id: tickets.attach.go
kind: ui-action
summary: Upload and attach the file (action tickets.attach.go)
group: create
spec_hash: 046a6ef21f6923ba
---

# tickets.attach.go

In the attach dialog: reads the file at the typed path, uploads it and attaches it to the ticket, then closes the dialog and says what was attached. A missing file, a folder or a file over 1 MiB is refused in the dialog, with the reason. A path that looks like a secret (`~/.ssh`, `.env`, `*.pem`, names with `key`, keychains), or a plan the server warns about, is shown first and needs a second `enter`. A relative path is taken from your home folder.

Example: `enter` after `~/Documents/notes.md`.

Why: one key from path to attached file, with nothing written when it cannot work.
