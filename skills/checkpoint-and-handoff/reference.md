# Work orders: reference

Rests on: RL-15, RL-18, RL-51, RL-93.

## Sending the ops

`create` of a handoff goes straight to `apply` with an `idempotency_key`. If `apply` will not take `accept_handoff` or `return_work` inline, `plan` it, then `apply` the plan. A `not_supported` answer means that part is not on this server yet: say so, and do not invent another shape.

## Relaying his answer

`{"op":"relay_answer","about":"FT-12","qs":[{"n":1,"q":"Keep the old light?","rec":"yes","gate":"other"}],"answers":[{"n":1,"choice":"yes"}],"words":"yes keep it","said_at":"2026-03-09T17:29"}`

`words` holds only what he typed. Leave out a question he did not answer.

## A handoff with no ticket

For a later chat with no order to issue, a plain handoff still works: `{"op":"create","kind":"handoff","fields":{"objective":"<line>","remaining":["<left>"],"receiver":"any"}}`. The receiver takes it with `accept_handoff`.

## Before you say done

Every done-line answered, every PR on its ticket, every "later" a ticket, claims released.
