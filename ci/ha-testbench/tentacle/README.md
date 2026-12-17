# Tentacle app testbench fixtures (FT-821 H4)

Synthetic journal entries in systemd's journal export format. The
`tentacle-app` job in `.github/workflows/ha-testbench.yml` fills in
`@REALTIME@`, `@MONOTONIC@` and `@BOOT@` on the runner and turns each file
into a `.journal` file with `systemd-journal-remote`, under a machine-id
folder, the shape HA OS has in `/var/log/journal`.

- `journal-old.export` is written before the app starts. The Tentacle starts
  at `--since now`, so it must never reach Kora.
- `journal-new.export` is written after the app started: an HA Core line
  (with its container name), a Supervisor line and a kernel line. Each must
  reach Kora.
