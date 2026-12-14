---
id: device_copy
kind: mcp-tool
summary: Copy files between a device and ARCADE
spec_hash: acfd1819a566ff21
---

# device_copy

Writes: yes

Copies a file or a folder from one of Flynn's devices to ARCADE, or a file from ARCADE to a device. Use it for a backup before a wipe, and to put files on a new device. After the copy landed, both ends are compared, and a copy that is not the same is thrown away.

## What it needs

- `device` (required): its name or its id like `DV-3`.
- `to` (required): `arcade` or `device`.
- `path` (required): the full path on the device. To a device it may also be a folder; the file keeps its name then. The folder has to be there: make it with a `run` first.
- `why` (required): up to 200 characters. It is recorded with the copy.
- `arcade_path`: the full path on ARCADE. To a device it is required. To ARCADE it may be left out: the copy then goes to `files/DV-3/` in claude's home folder, with the date in its name.
- `wait_s`: how long to wait for the end, 0 to 45 seconds, 30 when left out.
- `limit_min`: the time limit, 1 to 1440 minutes, 240 when left out.
- `session`: your session handle, see [brief](../mcp-tool/brief.md).

## What comes back

The same as `run` of the [device](../mcp-tool/device.md) tool, because a copy is a job on ARCADE. `output` says where the copy is, how big it is and its SHA-256. A big copy goes on by itself: follow it with `device` and `check`.

A folder arrives as one `.tar.gz` file, with its owners and rights. To put a folder back, send that file and unpack it with a `run`.

Nothing on ARCADE is ever overwritten. When a file on a device is replaced, the old one stays next to it, with `.before-` and the date behind its name, and the new one gets its owner and rights. A new file gets the rights it has on ARCADE and the owner of its folder.

When a file in a folder could not be read, the whole copy fails, so a backup never misses one quietly. A login that may not see a folder on a Mac (Documents, Desktop) is such a case.

## When it fails

- `illegal_state`: the device waits for Flynn's yes, or ARCADE itself is not on the device list. ARCADE needs a ready record with the address `localhost`.
- `unavailable`: the device is off, or the login was refused. See [device](../mcp-tool/device.md).
- `ok` is false: `output` says why, for example no such file, or no room. Nothing was changed then.

## Example

```
device_copy {"device": "bench", "to": "arcade", "path": "/home/claude/project", "why": "backup before the wipe"}
device_copy {"device": "bench", "to": "device", "path": "/etc/motd", "arcade_path": "/home/claude/files/DV-3/motd", "why": "put it back"}
```

## See also

- [device](../mcp-tool/device.md): run commands, and follow a copy
- [upload](../mcp-tool/upload.md): attach a file to a ticket
