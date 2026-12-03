# simplify

A lightweight Linux audio router and Bluetooth speaker grouper. Connect and
disconnect Bluetooth devices through BlueZ, group several audio sinks behind a
PipeWire virtual sink so they play in sync, unlink individual speakers, and
apply per-sink latency offsets to correct echo or drift.

## Requirements

- Rust (edition 2021 toolchain)
- BlueZ with a running `bluetoothd` (device connect/disconnect uses the D-Bus
  `org.bluez.Device1` interface)
- PipeWire and its command-line tools: `pw-dump`, `pw-link`, `pw-cli`
  (`pw-cli` creates and destroys the virtual group sink via
  `support.null-audio-sink`; no PulseAudio compatibility layer is needed)

The UI needs a graphical session; the CLI works headless.

## Build

```sh
cargo build --release --workspace
```

The binaries are `target/release/simplify` (CLI) and
`target/release/simplify-ui` (desktop UI).

## CLI

```sh
# List Bluetooth devices and PipeWire sinks
simplify devices

# List groups with their linked speakers
simplify groups

# Connect / disconnect by MAC address or (part of) the device name
simplify connect "Living Room Speaker"
simplify disconnect "AA:BB:CC:DD:EE:FF"

# Create a synchronized group from several sinks, then select
# "Group:<name>" as the output device in your sound settings
simplify group living-room bluez_output.one bluez_output.two

# Unsynchronize one speaker, or destroy the group entirely
simplify unlink living-room bluez_output.one
simplify ungroup living-room

# Apply a latency offset in milliseconds (negative advances the audio)
simplify sync bluez_output.one -25
```

Every command accepts `--json` for machine-readable output, for example
`simplify --json devices`. Sink queries match an exact node id, then an exact
node name or description, then a substring.

## Desktop UI

```sh
simplify-ui
```

The UI uses one group name for both creating and editing a group. It shows the
speakers actually linked to that group (read from PipeWire links), lets you
unlink them, and applies latency changes when a slider is released.

## Configuration

Group definitions are saved to `~/.config/simplify/config.json` (or
`$XDG_CONFIG_HOME/simplify/config.json`). Each group is keyed by its raw name,
so `living-room` and `living_room` stay distinct even though they map to the
same PipeWire node name.

```json
{
  "restore_on_startup": false,
  "groups": [
    { "name": "living-room", "members": ["bluez_output.one", "bluez_output.two"] }
  ]
}
```

Creating, unlinking, and ungrouping update this file automatically. Set
`restore_on_startup` to `true` to recreate saved groups when the UI starts;
unavailable speakers are reported rather than aborting the restore.

## Architecture

- `core` (`simplify-core`) owns all Bluetooth and PipeWire logic, a shared
  state layer, and the config store. PipeWire state is read from a single
  `pw-dump` snapshot; all helper commands check their exit status and report
  stderr. `AudioBackend`/`BluetoothBackend` traits keep the state layer
  testable with fakes.
- `cli` is a thin `clap` frontend.
- `ui` is a thin `eframe`/`egui` frontend. Long-running PipeWire and D-Bus work
  runs off the UI thread and returns results over a channel.

Run `cargo test --workspace` for unit tests of the parsing, name resolution,
state logic, and config persistence.

### Integration tests

Opt-in tests exercise the real audio stack:

```sh
SIMPLIFY_TEST_SINK=bluez_output.one \
cargo test -p simplify-core --test integration -- --ignored --nocapture
```

`SIMPLIFY_TEST_BT_DEVICE` is required for the Bluetooth test; setting
`SIMPLIFY_TEST_BT_CONNECT=1` also performs a connect/disconnect cycle. These
tests are ignored by default and run in a manual CI job on a self-hosted runner
with PipeWire and BlueZ.
