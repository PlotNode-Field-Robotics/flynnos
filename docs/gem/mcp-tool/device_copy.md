---
id: device_copy
kind: mcp-tool
summary: Copy files between a device and ARCADE, or put a small text file on a device
spec_hash: 54063e49651e3efc
---

# device_copy

Writes: yes

Copies a file or a folder from one of Flynn's devices to ARCADE, or a file from ARCADE to a device. Use it for a backup before a wipe, and to put files on a new device. After the copy landed, both ends are compared, and a copy that is not the same is thrown away.

## What it needs

- `device` (required): its name or its id like `DV-3`.
- `to` (required): `arcade` or `device`.
- `path` (required, except with `text`, below): the full path on the device. To a device it may also be a folder; the file keeps its name then. The folder has to be there: make it with a `run` first.
- `why` (required): up to 200 characters. It is recorded with the copy.
- `arcade_path`: the full path on ARCADE. To a device it is required, except with `text`. To ARCADE it may be left out: the copy then goes to `files/DV-3/` in claude's home folder, with the date in its name before the extension, so it still opens: `notes.md` lands as `notes-2026-12-15-175213.md`, `pack.tar.gz` as `pack-2026-12-15-175213.tar.gz`, and a folder `conf` as `conf-2026-12-15-175213.tar.gz`.
- `store_blob`: `true` to also store what landed as a blob, for a ticket. Only for copies to ARCADE, and only into its files folder (leave `arcade_path` out, or put it under `/home/claude/files`). When the copy ends within `wait_s`, the file is read back from the files folder and stored, recorded under the copy's job, so the bytes never pass through the model. A folder is stored as its `.tar.gz`.
- `attach`: an item id like `FT-12`; implies `store_blob`. Attaching is a plan op, so the answer gives the exact `plan` call as `next_call`; send it, then `apply`.
- `filename`: the name the blob is shown under. Left out: the device file's own name (a folder's with `.tar.gz`), not the dated name it landed under. A name that cannot be shown (a control or bidi character) falls back to the dated name, then to `copy-J-41`.
- `wait_s`: how long to wait for the end, 0 to 45 seconds, 30 when left out.
- `limit_min`: the time limit, 1 to 1440 minutes, 240 when left out.
- `session`: your session handle, see [brief](../mcp-tool/brief.md).


## A text file from the caller (FT-2027)

`to: "device"` with `filename`, `text` and `why`, and no `path`, puts one new plain text file on a device, for a file that is not on ARCADE.

- It lands only in `~/FlynnOS-inbox` of the login FlynnOS uses on that device (on a device set up with the setup line that is `claude`, so reading it from another account needs admin rights). The folder is made if missing and kept at 0700; the file is 0600.
- Endings: `md`, `txt`, `csv`, `json`, `yaml`, `toml`. At most 256 KiB, one file a call. The bytes are checked too: UTF-8, no NUL, no `#!`, no program or archive header.
- A file holding something shaped like a key or token is refused, and not recorded. This finds token shapes, not every password.
- Only ready Macs, Raspberry Pis and Linux devices, by what the record's `system` says. Refused: screens, ARCADE, any record that names Home Assistant, a PiKVM, or solar, battery or inverter equipment, and an unknown system. It needs the same permission as `device run`.
- Nothing is replaced: a taken name gets a dated one, and the answer gives the real path.
- The record (device, name, size, SHA-256, who, why, never the text) is written first; without it nothing is sent. A connection that breaks is `unknown`, never done.
- Undo: the answer's `next_call` removes the file only while its hash still matches.

An agent with `device run` can write any file anyway: these limits keep this path tidy, they do not stop an agent that goes around it.

## What comes back

The same as `run` of the [device](../mcp-tool/device.md) tool, because a copy is a job on ARCADE. `output` says where the copy is, how big it is and its SHA-256. A big copy goes on by itself: follow it with `device` and `check`, which waits up to `wait_s` for the end.

With `store_blob`, `store_blob` says what happened: `stored` true with the `blob` row as [upload](../mcp-tool/upload.md) gives it, or `stored` false with why, and for a failed store the `upload` call that retries it. A copy still running when the answer comes stores nothing yet: `device check` with `wait_s` waits for its end, then send `upload` with the path from its output. A copy that failed stores nothing. A copy that landed outside ARCADE's files folder is not stored (`code` `invalid_argument`).

A folder arrives as one `.tar.gz` file, with its owners and rights. To put a folder back, send that file and unpack it with a `run`.

Nothing on ARCADE is ever overwritten. When a file on a device is replaced, the old one stays next to it, with `.before-` and the date behind its name, and the new one gets its owner and rights. A new file gets the rights it has on ARCADE and the owner of its folder.

When a file in a folder could not be read, the whole copy fails, so a backup never misses one quietly. A login that may not see a folder on a Mac (Documents, Desktop) is such a case.

## When it fails

- `invalid_argument`: `store_blob` or `attach` on a copy to a device, or with an `arcade_path` outside the files folder.
- `not_supported`: `store_blob` on a server with no blob store.
- `illegal_state`: the device waits for Flynn's yes, or ARCADE itself is not on the device list. ARCADE needs a ready record with the address `localhost`.
- `unavailable`: the device is off, or the login was refused. See [device](../mcp-tool/device.md).
- `ok` is false: `output` says why, for example no such file, or no room. Nothing was changed then.

## Example

```
device_copy {"device": "<device>", "to": "arcade", "path": "/home/claude/project", "why": "backup before the wipe"}
device_copy {"device": "laptop", "to": "arcade", "path": "/Users/me/design.md", "attach": "FT-12", "why": "design doc for the ticket"}
device_copy {"device": "<device>", "to": "device", "path": "/etc/motd", "arcade_path": "/home/claude/files/DV-3/motd", "why": "put it back"}
```

## See also

- [device](../mcp-tool/device.md): run commands, and follow a copy
- [upload](../mcp-tool/upload.md): attach a file to a ticket
