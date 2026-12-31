---
id: @rule
kind: registry
summary: Every rule FlynnOS checks or has on record, one row each, and any one rule in full
spec_hash: 5b9edf96d42f5a1c
---

# @rule

The rules in one place. When a change is refused or warned about, the answer names a rule id, and this is where you read what that rule says.

## What comes back

`@rule` gives `clu_rules`, the checks built into FlynnOS (`id`, `code`, `says`, and whether each is in `enforce` or `shadow` mode), and `rule_records`, the rules kept as records, with the start of each one's text. Each row says how to `read` it.

`@rule/<id>` gives one rule. A built-in one comes with `says`, `fix`, `mode`, the kinds and fields it watches and the GEM pages that mention it. A rule record can be asked for by its id or its code.

## Example

```
get {"ids":["@rule"]}
get {"ids":["@rule/RL-49"]}
```

## See also

- [rule](../item-kind/rule.md): the record a standing rule is kept as
- [get](../mcp-tool/get.md): how lookup lists are read
