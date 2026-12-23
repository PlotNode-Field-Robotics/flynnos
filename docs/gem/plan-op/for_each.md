---
id: for_each
kind: plan-op
summary: Repeat one op once for each value in a list
spec_hash: 34487ddd6b0b41fb
---

# for_each

Repeats a template op once for each value. Use it for a batch that differs only in a name or an id. The copies count as ordinary ops in the plan.

## What it needs

- `values`: a non-empty list of strings, numbers or objects. A string may be at most 200 characters. An object, such as `{"subject":"...","body":"..."}`, holds strings and numbers under names (letters, digits or `_`, not starting with a digit), and fills several fields per copy. It is at most 8 KiB, and one copy takes at most 8 KiB of text from it. Every field it fills keeps its own limit. A key the template never uses (its `note` counts) is refused.
- `template`: one op, written like any other. In its strings, `{value}` becomes the value, `{i}` its place counting from 1, and `{prev}` the `as` handle the copy before it made (empty for the first). With object values, `{value.subject}` becomes that key of the value: `{value}` alone, or a key the value lacks, is refused. When no value is an object, `{value.subject}` stays as written.

No other name in braces is a placeholder: a template string holding one, such as `{valeu}` or `{index}`, is refused at its place, with the likely name to use. For a word in braces as plain text, double the braces: `{{name}}` becomes `{name}`, and `{{value}}` becomes `{value}`. Other braces, as in JSON text, stay as they are.

Handles made with `{i}` start at 1: `"as":"$t{i}"` makes `$t1`, `$t2` and so on, so a later op names `$t1`, not `$t0`. A handle that is not defined says which ones are.

The template may be a `comment`, one for each value. A template cannot hold another `for_each`, and is at most 8 KiB. The plan is at most 200 ops once expanded, and the usual limits on creates and links apply to the copies.

## What comes back

The plan has one row per copy, each pointing at its value in `/ops/n/values/k`. A problem in the template is reported once, at `/ops/n/template`, however many values hit it.

## When it fails

- `invalid_argument`: `values` empty or not a list, a value that is not a string, number or flat object or is over its size, a `{value.key}` the value lacks, no `template`, a template that nests or is too large, an unknown placeholder, or too many ops after expanding.
- Any refusal of the op the template makes (a bad id, a missing version) applies to each copy.

## Example

```
{"op":"for_each","values":["north","south"],"template":{"op":"create","kind":"task","fields":{"subject":"Check the {value} fence"}}}
```

Tag several items:

```
{"op":"for_each","values":["FT-5","FT-6"],"template":{"op":"tag","id":"{value}","tags":["shed"]}}
```

File two tickets with a body each:

```
{"op":"for_each","values":[{"s":"Fix the gate","b":"The latch sticks."},{"s":"Fix the pump","b":"It cycles."}],"template":{"op":"create","kind":"task","subject":"{value.s}","body":"{value.b}"}}
```

## See also

- [create](../plan-op/create.md): a common template
- [tag](../plan-op/tag.md): another
- [plan](../mcp-tool/plan.md): previews the expanded ops
