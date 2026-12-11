# ARCADE SSH banner

`10-flynnos` is the login banner for ARCADE: the FlynnOS lettering from the
Portal load screen in cyan (80 columns), the tagline in amber, then up to four
live lines:

- `build`: the installed build, from `/usr/local/share/flynnos/arcade-build`
  (the file `scripts/arcade-update.sh` writes);
- `flynnosd`: `systemctl is-active flynnosd`, with a 2 second limit;
- `uptime`: from `/proc/uptime`;
- `portal`: the host part of `PORTAL_URL` in `/etc/flynnos/arcade-update.env`.

A line whose value cannot be read is left out. The script never exits non-zero,
shows no IP address, serial or account name, and never sources the env file.

## Install

```sh
sudo install -m 0755 deploy/motd/10-flynnos /etc/update-motd.d/10-flynnos
run-parts /etc/update-motd.d | head -n 20   # preview (or: sudo /etc/update-motd.d/10-flynnos)
```

## Optional: turn off the stock Ubuntu parts

Not done by the install above. Each is switched off by removing its execute bit
(and back on with `chmod +x`). The usual ones on Ubuntu:

```sh
sudo chmod -x /etc/update-motd.d/00-header
sudo chmod -x /etc/update-motd.d/10-help-text
sudo chmod -x /etc/update-motd.d/50-motd-news
sudo chmod -x /etc/update-motd.d/85-fwupd
sudo chmod -x /etc/update-motd.d/88-esm-announce
sudo chmod -x /etc/update-motd.d/90-updates-available
sudo chmod -x /etc/update-motd.d/91-contract-ua-esm-status
sudo chmod -x /etc/update-motd.d/91-release-upgrade
sudo chmod -x /etc/update-motd.d/92-unattended-upgrades
sudo chmod -x /etc/update-motd.d/95-hwe-eol
sudo chmod -x /etc/update-motd.d/98-fsck-at-reboot
sudo chmod -x /etc/update-motd.d/98-reboot-required
```

On Debian, the static `/etc/motd` is printed after these; empty it if wanted.
