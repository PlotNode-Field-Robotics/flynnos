---
id: add a device
kind: guide
summary: Adding a device to FlynnOS, approving it in the Portal or in a chat, and taking it off again
spec_hash: c8d021d53300d87f
---

# add a device

A device is one of your own machines that Claude may work on: a Raspberry Pi, a Mac, a Linux server. This page covers the whole way: getting it on the list, saying yes to it, setting it up again after a wipe, taking it off, and what to do when something does not work.

## 1. Get the setup line

The setup line is one line that you run once on the device. It is not written here, because it holds your own FlynnOS address. Ask Claude in any chat to run the `device` tool with `do` set to `list`: the answer has the line, ready to copy, under `add_a_device`. It appears only when the FlynnOS service knows its Portal address (the `portal_origin` setting; see [flynnosd.portal](../settings/flynnosd.portal.md)).

It looks like this, with your own address in place of the placeholder:

```
curl -fsSL https://portal.example/api/v1/setup | sudo sh -s -- "bench" "test bench for the pump board"
```

The first word in quotes is the device's name and the second is what it is for. Keep both plain: letters, digits, spaces and a few signs such as `. _ - ( ) + /`. The name may have up to 40 characters, what it is for up to 60, and the name may not look like a device number such as `DV-3`.

## 2. Run it on the device

Run the line as the admin, on Linux or macOS. It needs `curl`, and on Linux `sudo`. It does these things on the device:

- It makes a login called `claude` with full admin rights (no password needed for `sudo`).
- It lets FlynnOS's key in for that login. The line holds no password and no secret.
- It turns the SSH server on, installing it first on Linux when it is missing.
- It tells FlynnOS the device's name, what it is for, what it runs, its addresses and its public SSH identity, and the device goes on the list as `waiting`.

A fresh Raspberry Pi has no admin to run it. Instead, save the card file on the SD card's boot partition as `user-data`; the `device` tool's `list` gives its address as `card_file`. On its first start the Pi does the same steps and keeps trying for about ten minutes, because it has no clock at first. Its log is in `/var/log/flynnos-setup.log`.

Running the line again is safe, also after a wipe.

## 3. Waiting: nothing runs yet

A new device is `waiting`. Nobody has checked it, so what it says about itself is only what it wrote. Claude cannot run anything on it until you say yes. Up to ten devices may wait at once; answer those first when you hit that limit.

## 4. Say yes

You can say yes in two places. Either way it is you who decides.

- **In the Portal.** Open Devices from the side menu, then the waiting device. Check the name, the addresses and the SSH fingerprint it gave (the short `SHA256:` text that `ssh-keygen -l` prints for its key), then press Approve. The page approves exactly the facts it showed: if the device changed in the meantime, nothing is approved, and the page shows the new facts. Your browser asks for your passkey: Touch ID on a Mac, Face ID on an iPhone, the fingerprint on a tablet. One passkey check approves exactly this one device and nothing else. If you cancel, nothing changes and you can try again.
- **In a chat.** Tell Claude yes to that device. Ask Claude for the device's SSH fingerprint first (`do` set to `list` shows it, and the old one when a device of that name is already on the list) and compare it, as in the Portal. Claude then uses `do` set to `accept` of the `device` tool. Claude must not do this without your word.

After yes, the device is `ready`, and Claude can run commands on it with full admin rights. The Devices page shows whether it is up or off; off is normal for a device that is asleep or switched off.

## 5. The same device set up again

When a device is wiped and set up again, it comes back as a new waiting record with the same name. FlynnOS notes this on the new record and will not accept it until you say which it is:

- **It is the device you know, set up again.** In the Portal choose "It is *name*, set up again". The page then shows the old and the new record side by side: address, login, port, system and SSH fingerprint. A different set of fingerprints (one more or one fewer counts) is normal after a wipe, because a wiped device makes new keys; if you did not wipe it, it may be another machine pretending to be this one, so do not approve it. FlynnOS approves a device only when everything it wrote can be shown in full: a host key that is no key, an address list past eight, or text longer than the page shows is refused, and the answer is to run the setup line on the device again. If two waiting devices have one name, the page says so and neither is approved until one is renamed. The older record keeps its name, notes and history and takes over the new identity and address; the new record is removed from the list. In a chat Claude does this with `replaces`.
- **It is another device.** Give it another name first (ask Claude in a chat to rename it), then approve it.

## 6. Taking one off the list

To end Claude's access to a device, ask Claude in a chat to set its `state` to `retired`. A retired device leaves the list and the Devices page and cannot be reached. Its past commands stay in the record. To take it back, run the setup line on it again.

## When something does not work

- **The line says the device did not take it on the list.** The login is ready, but FlynnOS did not answer. Check that the address in the line is reachable from the device, and run it again.
- **It never shows up.** Open Devices again; a device that was set up shows as waiting. Check that no more than ten wait already.
- **Claude says the device is off.** Nothing answered at its addresses: it may be asleep, unplugged or on another network. Wake it or plug it in; the Devices page shows up again within a few minutes.
- **Claude says the login was refused.** Run the setup line on the device again.
- **Claude says it is not the same device.** The device was wiped, or another machine has its address. Run the setup line again and say yes to it as the same device set up again.
- **The passkey check is cancelled or fails.** Nothing changed. Press Approve again.

## See also

- [Devices](../web-screen/devices.md): the page that lists your devices and has the Approve button
- [device](../mcp-tool/device.md): how Claude works on a device, and `accept`
- [device](../item-kind/device.md): the fields of a device record
