# Power change: reference

Rests on: RL-15, RL-51, RL-60, F-062.5, docs/design/devices.md section 8.2 (the safety case) and 8.3 (the approval; its Mac Touch ID channel was replaced by the iPhone Face ID flow of F-062.5).

## Safety case template

| Field | What to write | Example (made up) |
|---|---|---|
| equipment | the device, by asset id or name | `AS-1`, "Pump A controller" |
| setting | name and unit | "absorption voltage (V)" |
| old value | the live value, with the time it was read | "56.4, read 14:02" |
| new value | exactly what will be written | "56.0" |
| why | one or two plain sentences | "Maker's sheet lowers the limit for this cell type" |
| hazards | what could go wrong, and the limits that apply | "Overcharge above the maker's limit; undercharge shortens run time" |
| rollback | how to restore the old value, and who does it | "Write 56.4 back through the same flow" |
| citations | one per limit: asset or document, section, a quoted line | "AS-2 manual, section 4.1: '...'" |

Rules for the case:

- Values come from live reads and recorded assets, not memory. Readings that matter (state of charge, voltage, current, temperature, mode) carry their time; stale readings (the design uses 5 minutes) are read again.
- The new value must sit inside every cited limit. If it does not, do not submit; tell Flynn why.
- Say what you could not verify. Flynn reads the case; you cannot check a citation on his behalf.
- No keys, tokens or passwords (RL-51).

## The flow, in one picture

agent writes case -> submits the device op -> the call pauses and returns a Portal approval link -> Flynn opens it on his iPhone -> Face ID -> an approval record bound to that exact change -> the change goes through, once -> value read back.

Limits: single use; about 2 minutes once opened; a timeout is retried later; the agent never approves for him and never goes round it.

## Waiting on Flynn

For an unattended worker the pause is the end of the run: ticket `waiting_on` set to `owner`, a comment that says what he is asked to approve, the claim released with a typed wait on `flynn`.
