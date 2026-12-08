# EcoFlow phase

The testbench runs the EcoFlow reader (`crates/ecoflow-reader`) against its own
`ecoflow-fake` binary (synthetic frames, port 8055; the fake records every
control frame it receives to `fake-ecoflow.rec`). The workflow step skips with a
notice if the crate is missing. The assertions are in `tb ecoflow`
(`tools/ha-testbench/src/bin/tb.rs`): entity shape (units, device classes,
battery 0-100 %), no writable entities with writes off, and only the reader's one
plain read request (5/32/72) reaching the unit. Not covered yet: writes on.
