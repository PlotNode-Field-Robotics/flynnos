---
id: roadmap
kind: ui-lens
summary: UI lens `roadmap`
spec_hash: 35cb2a8ac3a57447
---

# roadmap

The projects roadmap lens: a flow chart of a project's stages with a stage pop-up over it.

- **Opens** with `P`; closes with `q`.
- **Reads** `get @roadmap` over a link of its own, in the background, on every open; `r` reads it again. It never writes: changing a roadmap is a `plan` and `apply` of the projects ops.
- **Moves** with `h j k l` or the arrows, `g g`, `G`; `enter` opens the stage; `[` and `]` change project.
- **Letters:** `f` puts a letter on every stage; type it to open that stage. In the stage pop-up, `f` letters the dependency chips and typing one jumps to that stage.

Why: the order of the build, what waits on what, and how far each part has got, in one picture.

See also [the screen](gem://ui-screen/roadmap.chart), [the data](gem://registry/roadmap), [stages](gem://item-kind/stage) and [steps](gem://item-kind/step).
