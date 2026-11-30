# nqptp-rs Implementation Backlog

## Milestone 0 — Foundation
- [x] Add crate/module layout for daemon, CLI, control, state, SHM, timing, network, PTP.
- [x] Establish error handling conventions and startup/shutdown entrypoint.
- [x] Add baseline CI commands (`cargo fmt --check`, `cargo clippy`, `cargo test`, `cargo check`).

## Milestone 1 — Control Plane and Client Isolation
- [x] Implement control packet parser for `<smi> <command> [args]`.
- [x] Implement command handling for `B`, `E`, `P`, `T`.
- [x] Implement per-client state lifecycle keyed by shared memory interface name.
- [x] Ensure one client’s `T` cannot clear another client’s state.

## Milestone 2 — Shared Memory ABI
- [x] Implement SHM opening/creation and lifecycle for each client.
- [x] Implement ABI-compatible struct writes with ordered main/secondary updates.
- [x] Validate layout/size/alignment against reference expectations.
- [x] Add integration tests for SHM version and consistency semantics.

### Milestone 2 — Remaining test tasks
- [x] Add Rust ABI layout assertions (`size`, `align`, `offset`) for SHM structs.
- [x] Add cross-language C↔Rust SHM interoperability test.
- [x] Add external-process read/write validation for SHM binary layout.
- [x] Add custom SHM directory lifecycle test to cover non-default base paths.
- [x] Run and capture Linux validation results (23/23 tests passed, 0 failed).

## Milestone 3 — PTP Ingestion and Message Parsing
- [ ] Open and monitor UDP 319/320 sockets for IPv4 and IPv6.
- [ ] Route packet handling by sender and message type.
- [ ] Parse Announce/Sync/Follow_Up structures required for offset derivation.
- [ ] Keep malformed packet handling explicit and observable in logs.

## Milestone 4 — Timing Core Parity
- [ ] Implement correction field normalization and precise origin timestamp handling.
- [ ] Implement offset smoothing and clamp behavior parity.
- [ ] Implement grandmaster change detection and change-offset tracking.
- [ ] Gate SHM publication based on per-client clock activity semantics.

## Milestone 5 — Maintenance Tasks and Clock Recovery
- [ ] Implement periodic scan for silent clocks.
- [ ] Implement wake-up announce sequence transmission flow.
- [ ] Add bounded retry and visibility for wake-up attempts.

## Milestone 6 — Regression and Hardening
- [ ] Port multi-client isolation regression scenario.
- [ ] Add deterministic fixture/replay tests for timing calculations.
- [ ] Add long-run soak checks (resource growth, socket error handling).
- [ ] Verify behavior under expected startup and signal shutdown paths.
