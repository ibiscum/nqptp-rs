# nqptp-rs Parity Matrix

Reference codebase: `ibiscum/nqptp` (develop)

| Area | Reference behavior | Rust target | Status |
|---|---|---|---|
| Licensing/compliance | GPLv2 | Keep GPLv2 text and metadata | Done |
| CLI and process lifecycle | `-V/-v/-vv/-vvv/-h`, signal-based shutdown | Persistent loop and SIGINT/SIGTERM shutdown; systemd container tested, deployed service verification pending | In progress |
| Socket bootstrap | UDP 319/320 + localhost control 9000 | Nonblocking IPv4/IPv6 binds and receive loop; live network verification pending | In progress |
| Control protocol | `<smi> <cmd> [args]` with `B/E/P/T` | Parser and UDP dispatcher; live client verification pending | In progress |
| Client isolation | State isolated per SMI name | Per-client state map keyed by SMI name | Done |
| Shared memory ABI | Versioned struct with main/secondary copies | ABI-compatible `#[repr(C)]` structs and ordered writes | Done |
| PTP parsing | Announce, Sync, Follow_Up message handling | Message parsing with clear type boundaries | Done |
| Timing smoothing | Offset + correction field + smoothing/clamping | Timing implementation and unit tests; live parity verification pending | In progress |
| Silent clock recovery | Wake-up announce sequence | Bounded retries and Announce transmission; live clock verification pending | In progress |
| Platform behavior | Linux-focused scope for this port stage | Linux automated tests; deployed service verification pending | In progress |
| Regression confidence | Multi-client isolation regression tests | Unit and UDP-level tests; full executable-to-client scenario pending | In progress |
