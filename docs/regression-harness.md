# Regression Harness (Issue #8)

Issue tracked: [#8](https://github.com/ibiscum/nqptp-rs/issues/8)

This repository now includes a concrete regression harness in `tests/regression_harness.rs`.

## What is covered

### 1) Multi-client isolation scenario

The harness models two clients (`/kitchen` and `/foyer`) and verifies:
- each client has independent control/state handling
- clearing timing on one client does not alter the other client
- each client's SHM view remains independent

### 2) SHM version and consistency checks

The harness verifies:
- `version == NQPTP_SHM_STRUCTURES_VERSION`
- updates keep `main` and `secondary` copies identical
- clearing master data resets fields deterministically

### 3) Control parser and state transition coverage

The harness and unit tests together validate:
- parsing of `T/B/E/P` messages
- malformed frame rejection (`unknown command`, unexpected args)
- expected state transitions for `T`, `B`, and `E`

## Supporting code added

- `src/control.rs`
  - typed parse errors
  - strict argument validation for commands
  - parser unit tests
- `src/state.rs`
  - control-message application to daemon state
  - per-client lookup helpers
  - state transition unit tests
- `src/shm.rs`
  - `ShmWriter` abstraction with ordered update semantics
  - SHM unit tests for version/consistency

## Validation

Run:

- `cargo fmt --check`
- `cargo clippy --all-targets`
- `cargo test`
- `cargo check`
