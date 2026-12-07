---
id: flynnos --try
kind: cli
summary: flynnos flag --try
spec_hash: 2d05fdea8d0f44aa
---

# flynnos --try

Apply, but go back by itself after SECS seconds unless you run `flynnos keep`. Use it whenever a change could cut you off, such as one made over ssh.

```
flynnos apply --yes --try 120
```

It needs a generation to go back to, so run a plain `flynnos apply` once first. While a try is waiting nothing else can be applied.
