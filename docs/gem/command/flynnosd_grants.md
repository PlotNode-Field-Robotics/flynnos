---
id: flynnosd grants
kind: command
summary: See, approve and cancel the access you give to remote AI apps, and manage the owner PIN
spec_hash: f9c19c3be1a45664
---

# flynnosd grants

`flynnosd grants` is where you, the owner, control remote access to FlynnOS over MCP. When an AI app out on the internet asks to connect, FlynnOS opens a consent page. You approve it with your owner PIN on that page, or from this box with `grants approve`. What you approve becomes a grant: a named, limited pass that you can look at and cancel here. You touch this when you set the PIN, when a request is waiting, when you want to see who has access, and when something looks wrong and you want every pass dead at once.

Run these commands as the service's user, on the machine that runs the service (for example `sudo -u flynnos flynnosd grants list`). They read and write the `auth/` folder inside the data folder, so they work whether the service is running or not. They use the same settings file and data folder as the service (see [flynnosd](../command/flynnosd.md) for `--config` and `--data-dir`). If the data folder is not there they stop and say so. A PIN or a secret you type is not shown on a terminal.

If you think a grant has leaked, revoke it first and ask questions after: `flynnosd grants revoke --all` ends every live grant now.

## Commands

### flynnosd grants set-pin
<!-- gem: cli/flynnosd grants set-pin | 0edf87c5cd5840ce -->

Use: `flynnosd grants set-pin`

Sets or changes the owner PIN that you type on the consent page.

Changes: stores a hash of the new PIN (never the PIN itself), and clears the PIN lock and every blocked source. Grants that are already live stay as they are.

It asks for the PIN twice and refuses if they differ, saying nothing changed. The PIN must be 8 to 128 characters, with no control characters and no space at the start or end. A PIN of digits only and under 10 characters is allowed, with a note that it is weak if the hash file is ever copied. Letters or a longer PIN are better.

```
sudo -u flynnos flynnosd grants set-pin
```

It ends with `PIN set. Live grants are unchanged; the PIN lock is cleared.`

### flynnosd grants unlock
<!-- gem: cli/flynnosd grants unlock | 918adb2c92481cda -->

Use: `flynnosd grants unlock`

Opens the PIN again after too many wrong tries, and lets blocked sources try again.

Changes: clears the PIN lock and the list of blocked sources. No PIN, grant or setting changes.

Use it when `grants list` says the PIN is locked, or a source is blocked, and you know the tries were yours.

```
sudo -u flynnos flynnosd grants unlock
```

It prints `PIN and blocked sources unlocked.`

### flynnosd grants list
<!-- gem: cli/flynnosd grants list | 5401d95b6e1b02ff -->

Use: `flynnosd grants list`

Shows every grant, live, expired or revoked, and warns if the PIN is locked or a source is blocked.

Changes: nothing, it only looks.

Each grant takes two lines: its id, its state (`live`, `expired`, or `revoked` with the time and reason), the client, the label, the agent and the scopes; then when it was approved and how (`pin` on the page, `local` from this box), when it was last used, when it ends if it is left idle, and when it ends in any case (`never` when it has no end). Use the id with `grants revoke`.

```
sudo -u flynnos flynnosd grants list
```

```
gabc123  live  client Example App  label main  agent example-agent  scopes flynnos:read flynnos:write
    approved 2026-12-01 09:30 by local  last used 2026-12-12 18:02  idle end 2027-01-11 18:02  end never
```

With nothing to show it prints `no grants`. If the PIN is locked, the last lines say so and name `flynnosd grants unlock`; each blocked source is listed as `source ADDRESS is blocked`.

### flynnosd grants pending
<!-- gem: cli/flynnosd grants pending | bd7355adf554a1c4 -->

Use: `flynnosd grants pending`

Lists the consent pages that are open and waiting for you right now.

Changes: nothing, it only looks.

Each line has the short id shown on the page, when it was opened, where it came from, which client asked, and the scopes it asks for. A line ends with `(approved here)` if you already approved it with `grants approve` and it only waits for Continue on the page. A consent page lives 5 minutes, then it drops off the list.

```
sudo -u flynnos flynnosd grants pending
```

```
K7Q2  opened 2026-12-13 10:14  from 192.0.2.44  client Example App  asks flynnos:read
```

With nothing waiting it prints `no consent pages are waiting`.

### flynnosd grants approve
<!-- gem: cli/flynnosd grants approve | 39993f4b7892ef06 -->

Use: `flynnosd grants approve ID [--scopes S] [--label NAME]`

Approves a waiting consent page from this box, so you do not type the PIN on the page.

Changes: marks that page as approved here. The grant itself is made when the page's Continue button is pressed. Needs a `[remote]` part in the settings file.

Give it the short id the page shows (any letter case). It prints the request, with the client, where it came from, the redirect address and the scopes it asks for, and then asks `Approve? [y/N]`. Only `y` or `yes` approves; anything else prints `not approved` and exits 1. Approve only a page you opened yourself a moment ago, with the same id. After approval, press Continue on that page.

With no `--scopes` the client's preselected scopes are used. With no `--label` the label is `main`. It refuses scopes the client may not have, and an unknown id says `no waiting request` (requests expire after 5 minutes).

```
sudo -u flynnos flynnosd grants approve K7Q2 --scopes "flynnos:read" --label laptop
```

On success it prints `approved K7Q2 with flynnos:read as label laptop; press Continue on that page to finish`.

### flynnosd grants revoke
<!-- gem: cli/flynnosd grants revoke | 71f2c9112fe1902a -->

Use: `flynnosd grants revoke GRANT | --all`

Ends one grant, or all live grants, at once.

Changes: the grant stops working now, with the reason "revoked by the owner". The app has to ask for access again, and you have to approve it again.

Give the grant id from `grants list`, or `--all`. It prints how many were revoked and their ids. A grant id that is not live fails with `no live grant`, and giving both an id and `--all`, or neither, is refused.

```
sudo -u flynnos flynnosd grants revoke gabc123
sudo -u flynnos flynnosd grants revoke --all
```

## Options

### flynnosd --scopes
<!-- gem: cli/flynnosd --scopes | 152286db4b3fa0e1 -->

Use: `--scopes` SCOPES: grants approve, the scopes to grant

For `grants approve`: the scopes to grant, as one quoted, space separated string, such as `"flynnos:read flynnos:write"`.

It cannot ask for more than the client is allowed. `flynnos:write` needs `flynnos:read` with it. An unknown scope is refused and named. Left out, the client's preselected scopes are used.

```
sudo -u flynnos flynnosd grants approve K7Q2 --scopes "flynnos:read"
```

### flynnosd --label
<!-- gem: cli/flynnosd --label | b185bf0e3e693b85 -->

Use: `--label` NAME: grants approve, the grant's label

For `grants approve`: the name of the grant, so you can tell passes apart in `grants list`. It is 1 to 16 characters from `a` to `z`, `0` to `9` and `-`. The default is `main`.

```
sudo -u flynnos flynnosd grants approve K7Q2 --label phone
```

### flynnosd --all
<!-- gem: cli/flynnosd --all | 4d5eca5a56dd08c0 -->

Use: `--all`: grants revoke, every grant

For `grants revoke`: revoke every live grant instead of one. Use it when you do not know which pass is the problem. Nothing else is touched: the PIN and the settings stay.

```
sudo -u flynnos flynnosd grants revoke --all
```

## See also

- [flynnosd](../command/flynnosd.md): the options every command takes
