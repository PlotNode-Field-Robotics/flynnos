---
id: flynnos --live
kind: cli
summary: flynnos flag --live
spec_hash: 6892d41c8002037e
---

# flynnos --live

For `flynnos bridge doctor`: besides reading each app's settings, start its
connection line once, send one hello and wait a few seconds for a reply, then
stop it. Without `--live` the doctor only reads files and never connects.
