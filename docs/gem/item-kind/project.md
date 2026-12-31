---
id: project
kind: item-kind
summary: A thing being built, with a roadmap of stages and steps, and progress worked out from them
spec_hash: 40b1993c377fee4f
---

# project

A project (`PJ-n`) is a thing being built that is too big for one ticket: FlynnOS, a rover, a solar shed. It owns a roadmap made of stages (`ST-n`), and each stage is made of steps (`SP-n`). Use an `epic` to group tickets toward a goal. Use a project when you want the order of the work, what waits for what, and a progress figure worked out from the real tickets.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. The project's name, at most 120 characters. |
| `status` | `active` (the default), `paused`, `done` or `dropped`. You set it by hand. |
| `confirm` | `unconfirmed` (the default for a new project) or `confirmed`. Only the owner confirms a project or takes the confirmation back (rule `RC-006`). |
| `body` | What it is, in Markdown, up to 16,384 characters |

Worked out on every read and never stored: `stages` (`{total, done}`, a stage counts as done when its stored status is `done`), `steps_done`, `steps_total` and `progress` (0 to 1, by the effort of the steps). Steps that were dropped are left out of the sums. Read the whole roadmap with `get @roadmap`.

A stage sits in a live project. A project that still has live stages cannot be voided: void its stages, and their steps, in the same plan (rule `PJ-001`).

## Statuses

You set the status by hand. Progress never changes it.

### active
<!-- gem: status/project.active | b8bb13915e437e72 -->

Where every project starts: it is being worked on. Once you have confirmed it, `brief` lists it with your projects.

### paused
<!-- gem: status/project.paused | a39c4a4f76a92b5b -->

Set aside for now. You record it by hand and nothing else changes: the project still counts as open, and `brief` lists it like an active one.

### done
<!-- gem: status/project.done | d2667c1e1cda4b88 -->

You say the project is finished. It reads as closed and `brief` no longer lists it. Its stages and steps keep what they hold.

### dropped
<!-- gem: status/project.dropped | 478a7070d2e85bc0 -->

You gave the project up without finishing it. It reads as closed and leaves the list in `brief`, but nothing is deleted.

## Example

A whole roadmap goes in one plan, with a `$handle` to name what you just made:

```
{"op":"create","kind":"project","as":"$p","fields":{"name":"Rover","body":"A small wheeled rover for the yard."}}
{"op":"create","kind":"stage","parent":"$p","fields":{"name":"Chassis","type":"hardware"}}
```

## See also

- [stage](../item-kind/stage.md): one box of the roadmap
- [step](../item-kind/step.md): one piece of work in a stage
- [epic](../item-kind/epic.md): a goal that holds other tickets
- [roadmap](../registry/roadmap.md): the whole roadmap in one read
- [links](../guide/links.md): how stages wait for each other
