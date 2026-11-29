# nqptp-rs Parity Matrix

Reference codebase: `ibiscum/nqptp` (develop)

| Area | Reference behavior | Rust target | Status |
|---|---|---|---|
| Licensing/compliance | GPLv2 | Keep GPLv2 text and metadata | Done |
| CLI and process lifecycle | `-V/-v/-vv/-vvv/-h`, signal-based shutdown | Equivalent CLI + graceful lifecycle | In progress |
| Socket bootstrap | UDP 319/320 + localhost control 9000 | Equivalent binds and nonblocking receive loop | Planned |
| Control protocol | `<smi> <cmd> [args]` with `B/E/P/T` | Parser + dispatcher with strict validation | In progress |
| Client isolation | State isolated per SMI name | Per-client state map keyed by SMI name | In progress |
| Shared memory ABI | Versioned struct with main/secondary copies | ABI-compatible `#[repr(C)]` structs and ordered writes | In progress |
| PTP parsing | Announce, Sync, Follow_Up message handling | Message parsing with clear type boundaries | Planned |
| Timing smoothing | Offset + correction field + smoothing/clamping | Deterministic smoothing engine with test vectors | Planned |
| Silent clock recovery | Wake-up announce sequence | Scheduled maintenance task | Planned |
| Platform behavior | Linux/FreeBSD/macOS specifics | Platform modules and feature-gating | Planned |
| Regression confidence | Multi-client isolation regression tests | Rust integration + fixture replay tests | Planned |
