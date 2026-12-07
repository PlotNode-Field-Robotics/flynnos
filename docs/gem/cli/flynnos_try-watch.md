---
id: flynnos try-watch
kind: cli
summary: flynnos try-watch
spec_hash: fc9d68132587f993
---

# flynnos try-watch

The watcher that `flynnos apply --try SECS` starts for you in the background. It waits for the deadline and, unless you ran `flynnos keep`, goes back to the generation before. You do not run it yourself.

It runs on its own, so dropping your ssh connection does not stop it. That is the point: a change that cuts you off still undoes itself.
