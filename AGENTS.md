# AGENTS.md — `simplify` Workspace Guide

## Project Overview
`simplify` is a lightweight Linux audio router and Bluetooth speaker grouper built in Rust. It lets users connect/disconnect Bluetooth devices via BlueZ, group multiple audio sinks into a PipeWire virtual sink so playback plays across speakers simultaneously, unlink/ungroup devices to unsynchronize them, and apply per-sink latency offsets to fix audio echo or drift.

Keep the footprint lean: avoid Electron or heavy web runtimes, keep low-level audio/Bluetooth logic in `core`, and keep `cli` and `ui` as thin frontends over `core`.

---

## Repository Structure
```text
.
├── Cargo.toml           # Workspace root (members: "core", "cli", "ui")
├── README.md
├── core/                # Shared audio graph, BlueZ D-Bus, and state engine
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs
│       ├── bluez.rs
│       └── pipewire.rs
├── cli/                 # Terminal interface (`cli`) using `clap`
│   ├── Cargo.toml
│   └── src/
│       └── main.rs
└── ui/                  # Lightweight desktop UI (`ui`) using `eframe` + `egui`
    ├── Cargo.toml
    └── src/
        └── main.rs