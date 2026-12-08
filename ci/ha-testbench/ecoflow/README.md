# EcoFlow fake (stub)

Not built yet. This is where the frame-replay fake for the EcoFlow DELTA Pro
reader goes (branch `ecoflow-wifi`, F-051).

What the testbench needs from it (same pattern as `fake-eg4` and `fake-eero`):

- A TCP server on 127.0.0.1 (the reader connects to port 8055 on the real
  device; the port must be configurable for the fake) that replays **synthetic**
  frames: 0xAA 0x02 framing with CRC8 (header) and CRC16 (body), taken from
  `crates/ecoflow-reader/tests/fixtures/delta_pro_frames.txt` on that branch.
  `crates/ecoflow-reader/src/fake.rs` there may already be most of it; if so,
  expose it as a small binary and call it from here.
- Write it in Rust (a bin in `tools/ha-testbench/src/bin/fake-ecoflow.rs`, or
  reuse the reader crate's own fake behind a feature).
- A phase in `tools/ha-testbench/src/bin/tb.rs` (`tb ecoflow`) that asserts the
  entities the reader publishes (state of charge, input and output watts,
  device classes and units), like `tb eg4` does.
- A step in `.github/workflows/ha-testbench.yml`, marked `# ECOFLOW` in the
  scenario list, after the eero step. Add the new reader to the
  `cargo build` line there.

The fake must never be pointed at a real device, and nothing in it may hold
a real serial number, address or account.
