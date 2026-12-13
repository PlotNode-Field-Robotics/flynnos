---
id: flynnosd secrets
kind: command
summary: Store, list, replace and remove the passwords, tokens and keys FlynnOS uses to reach your devices
spec_hash: c7af5092153e01c1
---

# flynnosd secrets

`flynnosd secrets` is the one place where the passwords, tokens and keys for your devices are kept. A device in your settings file only names a secret, like `ha.admin-token`. The value lives here and nowhere else: not in the settings, not in the ledger, not in the logs, not in AI tool answers. You touch this when you connect a new device, when you change a password on one, and when you suspect a value has leaked.

Be careful with two things. A value is stored as it is, protected only by file permissions, so anyone who is root on this machine can read it. And the secrets folder is never put into an export or a backup made by `flynnosd export`, so keep your own copy of every value somewhere safe, or you will have to make new ones after a rebuild.

Run these commands as the service's user, on the machine that runs the service (for example `sudo -u flynnos flynnosd secrets list`). They work on the `secrets/values/` folder inside the data folder, whether the service is running or not, and use the same settings file and data folder as the service (see [flynnosd](../command/flynnosd.md) for `--config` and `--data-dir`).

A value is read from standard input, never from the command line, so it does not end up in your shell history or in the process list. On a terminal what you type is not shown. A value is 8 to 16384 bytes. A key file (a block that starts with `-----BEGIN` and ends with a `-----END` line) is read whole when you pipe it in. A name is letters, digits, `.`, `_` and `-`, starting with a letter or digit, up to 64 characters.

When a value is replaced or removed, FlynnOS keeps the old one for 7 days, only so it can hide it if it ever shows up in the output of a device. It is never shown again.

## Commands

### flynnosd secrets list
<!-- gem: cli/flynnosd secrets list | 8d87e0a5b07a7ba8 -->

Use: `flynnosd secrets list`

Shows every stored secret: name, kind, size, when it last changed and how many times it was rotated. Never the value.

Changes: nothing, it only looks.

```
sudo -u flynnos flynnosd secrets list
```

```
ha.admin-token  token  43 bytes  changed 2026-11-02 08:15 (41 d ago)  rotated 1x
```

With nothing stored it prints `no secrets`.

### flynnosd secrets show-meta
<!-- gem: cli/flynnosd secrets show-meta | 5580e6d74f796f19 -->

Use: `flynnosd secrets show-meta NAME`

Shows the same line as `list`, for one secret: a safe way to check that this is the one you think, and how old it is.

Changes: nothing, it only looks. A name that does not exist fails with `no secret with that name`.

```
sudo -u flynnos flynnosd secrets show-meta ha.admin-token
```

### flynnosd secrets add
<!-- gem: cli/flynnosd secrets add | 028caad732d7c2f0 -->

Use: `flynnosd secrets add NAME [--kind KIND]`

Stores a new secret.

Changes: writes a new private file in the secrets folder. It refuses a name that is already taken (use `edit` or `rotate`), a bad name, and a value shorter than 8 characters.

It asks for the value (`value for NAME: `) or reads it from a pipe. Use `--kind` to say what it is; the default is `token`.

```
sudo -u flynnos flynnosd secrets add ha.admin-token --kind token
cat id_ed25519 | sudo -u flynnos flynnosd secrets add nuc.key --kind key
```

It prints `stored NAME (N bytes)`.

### flynnosd secrets edit
<!-- gem: cli/flynnosd secrets edit | 5f3b450602c30d17 -->

Use: `flynnosd secrets edit NAME`

Replaces the value of a secret by hand, for example to fix a typo.

Changes: the stored value. The old value stays hidden for 7 days. It is not counted as a rotation. Giving the value it already has is refused.

```
sudo -u flynnos flynnosd secrets edit ha.admin-token
```

It prints `replaced NAME (N bytes)`. Use `rotate` when you change the value on purpose because it may have been seen.

### flynnosd secrets rotate
<!-- gem: cli/flynnosd secrets rotate | 6b2337278c5c1935 -->

Use: `flynnosd secrets rotate NAME [--generate]`

Replaces the value as a rotation.

Changes: the stored value, and the rotation count shown by `list`. The old value stays hidden for 7 days. Giving the value it already has is refused.

Change the value on the device too, or FlynnOS will keep using one the device no longer accepts. With `--generate` FlynnOS makes the value for you and prints it once.

```
printf '%s\n' "$NEW_VALUE" | sudo -u flynnos flynnosd secrets rotate ha.admin-token
sudo -u flynnos flynnosd secrets rotate ha.admin-token --generate
```

It prints `rotated NAME (N bytes); the old value stays masked for 7 days`.

### flynnosd secrets remove
<!-- gem: cli/flynnosd secrets remove | 4248c4d1fcbb8c4e -->

Use: `flynnosd secrets remove NAME`

Deletes a secret.

Changes: removes it for good. Its last value stays hidden for 7 days, then is forgotten. A device that still names the removed secret fails with an error instead of running without it.

```
sudo -u flynnos flynnosd secrets remove ha.admin-token
```

It prints `removed NAME`. A name that does not exist fails with `no secret with that name`.

## Options

### flynnosd --kind
<!-- gem: cli/flynnosd --kind | 7d9bf968f9029164 -->

Use: `--kind` KIND: secrets add, one of token, password, key, other (default token)

For `secrets add`: what the secret is, one of `token`, `password`, `key` or `other`. The default is `token`. It is only a label shown by `list`; it changes nothing about how the value is stored or hidden. Any other word is refused.

```
sudo -u flynnos flynnosd secrets add nuc.key --kind key
```

### flynnosd --generate
<!-- gem: cli/flynnosd --generate | 521bcac94836f811 -->

Use: `--generate`: secrets rotate, make a random value and print it once

For `secrets rotate`: FlynnOS makes the new value instead of asking for one. It is 32 random bytes from the system, written as 64 hex characters, and printed once as `new value for NAME (shown once): ...`. Copy it to the device at once: it cannot be shown again.

```
sudo -u flynnos flynnosd secrets rotate ha.admin-token --generate
```

## See also

- [flynnosd](../command/flynnosd.md): the options every command takes
