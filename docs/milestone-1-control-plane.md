# Milestone 1 Implementation Notes

This document records Milestone 1 delivery for control-plane parsing and per-client isolation.

## Scope

Milestone 1 goals:
- implement control packet parsing for `<smi> <command> [args]`
- implement command handling for `B`, `E`, `P`, `T`
- implement per-client state lifecycle keyed by shared memory interface name
- guarantee one client's `T` does not clear another client's state

## Delivered

### Control parsing

In `src/control.rs`:
- parsing now returns typed `ControlParseError`
- `B`, `E`, `P` reject unexpected arguments
- `T` accepts optional peer list
- unknown commands are rejected explicitly

### Control-to-state application

In `src/state.rs`:
- `apply_control_message` now applies `B/E/P/T` behavior to a target client
- per-client state is keyed by shared memory interface name
- state updates are bounded with:
  - `MAX_CLIENTS = 16`
  - `MAX_CLOCKS = 64`
  - `MAX_CLIENT_INTERFACE_NAME_LEN = 63`
- limit and validation failures return typed `StateError`

### Runtime integration point

In `src/daemon.rs`:
- `process_control_frame` bridges parser + state update as one call
- parse and state errors are surfaced through `DaemonError`

## Tests added/updated

### Unit tests

- `src/control.rs`
  - parse timing with peers
  - reject unknown command
  - reject unexpected arguments
- `src/state.rs`
  - begin transition behavior
  - client-isolated timing reset behavior
  - client limit enforcement
  - per-client clock table bound enforcement
- `src/daemon.rs`
  - control frame processing updates state
  - client limit error propagation

### Regression tests

- `tests/regression_harness.rs`
  - control parser + transitions coverage
  - multi-client isolation behavior
  - SHM version/consistency regression checks

## Validation

Validated with:
- `cargo fmt --check`
- `cargo clippy --all-targets`
- `cargo test`
- `cargo check`
