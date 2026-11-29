# Milestone 0 Implementation Notes

This document records the concrete implementation and documentation work completed for Milestone 0.

## Scope

Milestone 0 goals:
- establish crate/module foundation
- establish startup/error handling baseline
- establish baseline validation commands

## Delivered

### 1) Module foundation

The crate now has explicit module boundaries under `src/`:
- `daemon`
- `cli`
- `control`
- `state`
- `shm`
- `timing`
- `net`
- `ptp`

All are exported via `src/lib.rs`, and `src/main.rs` invokes the daemon entrypoint.

### 2) Startup and error handling baseline

The daemon entrypoint now:
- parses CLI arguments with a typed parser
- returns explicit typed errors (`DaemonError`)
- handles `-h` and `-V` output paths
- returns non-zero process exit status through `main` on failure

This keeps startup behavior explicit while the runtime loop is still being implemented in later milestones.

### 3) Baseline validation command set

The baseline command set for local and CI validation is:
- `cargo fmt --check`
- `cargo clippy --all-targets`
- `cargo test`
- `cargo check`

These commands are validated locally and are the required baseline for milestone-level verification.

### 4) Initial tests

Added initial unit tests for CLI parsing in `src/cli.rs`:
- accepts `-V` and verbosity parsing
- rejects unknown options with explicit error text

## Notes

- Full daemon socket lifecycle, signal orchestration, and runtime event loop are intentionally deferred to Milestone 1+.
- This milestone is intended to stabilize project shape and quality gates before protocol and runtime behavior are layered in.
