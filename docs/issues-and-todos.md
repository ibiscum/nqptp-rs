# nqptp-rs Issues and TODOs

This document tracks concrete issue-sized work items for the Rust port.

## Issues

### Issue 1 — CLI Parity (`-V/-v/-vv/-vvv/-h`)
- **Goal:** Match reference command-line behavior and failure modes.
- **Status:** Done
- **Acceptance criteria:**
  - Unknown options fail with a clear error.
  - Verbosity levels are represented internally.
  - Version/help switches are exposed in parsed args.

### Issue 2 — Control Message Parser
- **Goal:** Parse `<smi> <command> [args]` reliably.
- **Status:** Done
- **Acceptance criteria:**
  - Supports `B`, `E`, `P`, `T [peer ...]`.
  - Rejects malformed/unknown command frames.
  - Preserves SMI name as client key.

### Issue 3 — Per-Client State Isolation
- **Goal:** Maintain independent state per SMI interface.
- **Status:** Done
- **Acceptance criteria:**
  - New SMI creates isolated state.
  - Clearing one client does not affect others.
  - Supports bounded client/table sizes.

### Issue 4 — SHM ABI and Writer
- **Goal:** Publish compatible timing state with ordered writes.
- **Status:** Done
- **Acceptance criteria:**
  - Struct layout is ABI-safe and versioned.
  - Main then secondary copy semantics are preserved.
  - Reader-side consistency expectations are documented.

### Issue 5 — UDP Socket Layer (319/320/9000)
- **Goal:** Open and manage required sockets.
- **Acceptance criteria:**
  - Bind PTP event/general ports and localhost control port.
  - Nonblocking receive loop with explicit error handling.
  - Packet metadata sufficient for downstream processing.

### Issue 6 — PTP Message Parsing
- **Goal:** Parse Announce/Sync/Follow_Up packet families.
- **Acceptance criteria:**
  - Message type detection from header nibble.
  - Required fields extracted safely.
  - Truncated/invalid packets rejected cleanly.

### Issue 7 — Timing Smoothing Engine
- **Goal:** Reproduce offset smoothing and clamp behavior.
- **Acceptance criteria:**
  - Offset and smoothed offset computed from samples.
  - Reset semantics when activity state changes.
  - Coverage with fixture-based tests.

### Issue 8 — Regression Harness
- **Goal:** Guard parity with stable tests.
- **Status:** Done
- **Acceptance criteria:**
  - Multi-client isolation scenario implemented.
  - SHM version/consistency test present.
  - Control parser and state transition tests included.

## Immediate TODO Queue (Implementation Order)
1. Complete daemon startup flow and CLI exit paths.
2. Wire control parser into daemon state updates.
3. Add SHM writer abstraction and tests for layout/consistency.
4. Add socket layer and packet dispatch scaffolding.
5. Implement timing core and parity tests.
