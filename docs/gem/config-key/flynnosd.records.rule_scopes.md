---
id: flynnosd.records.rule_scopes
kind: config-key
summary: flynnosd config key `records.rule_scopes`
spec_hash: fc92c3860a4c0930
---

# flynnosd.records.rule_scopes

`[records.rule_scopes]` says which rule scopes each surface is served: a table of principal name to a list of scopes (`all`, `code`, `pm`, or a project id like `PJ-12`). A principal not listed gets `["all"]`. Defaults: desk-a, desk-b and phone get `all` and `pm`; code, hook and runner get `all` and `code`.

```toml
[records.rule_scopes]
desk-a = ["all", "pm"]
code = ["all", "code"]
```
