# SHM Purpose and Flow Across Clients

This document explains how shared memory (SHM) is used in `nqptp-rs`, why it is per-client, and how updates flow from control/PTP handling into client-visible timing data.

## Why SHM exists

`nqptp-rs` computes timing information (master clock identity and offsets) that client processes need to read frequently and cheaply.  
Using per-client SHM provides:

- low-overhead reads for clients
- isolation between clients
- deterministic handoff semantics (`main` then `secondary`)

## Core idea: one SHM segment per client

Each client identifies itself with an interface name (for example `/nqptp-room1`) in control messages.  
That interface name maps to:

- one isolated client state record
- one isolated SHM segment

This prevents one client’s control operations (like `T` clear timing) from wiping another client’s timing output.

## SHM data shape

Current SHM record structure:

- `version` (`NQPTP_SHM_STRUCTURES_VERSION`)
- `main` (`ShmStructureSet`)
- `secondary` (`ShmStructureSet`)

`ShmStructureSet` contains:

- `master_clock_id`
- `local_time`
- `local_to_master_time_offset`
- `clock_change_offset`
- `master_clock_start_time`

Writer semantics:

1. write `main`
2. memory fence
3. copy `main -> secondary`
4. memory fence

Reader expectation: treat data as valid when `main == secondary`.

---

## Sequence diagram: control/event to SHM publication

```mermaid
sequenceDiagram
    participant C as Client
    participant D as nqptp-rs daemon
    participant S as ClientState(/client)
    participant M as ClientShmManager
    participant SHM as SHM segment (/client)
    participant R as Client reader

    C->>D: UDP control frame: "/client T 192.168.1.10"
    D->>S: apply_control_message(T)
    D->>M: create_or_open_client("/client")
    M->>SHM: create/open + initialize version if needed

    Note over D,S: Later: PTP Follow_Up/Sync processing computes timing set

    D->>M: update_master_clock_info(Some(set))
    M->>SHM: write main
    M->>SHM: memory fence
    M->>SHM: copy main -> secondary
    M->>SHM: memory fence + flush

    R->>SHM: read main and secondary
    R->>R: accept sample when main == secondary
```

---

## Sequence diagram: isolation when one client clears timing

```mermaid
sequenceDiagram
    participant CK as Kitchen client
    participant CF as Foyer client
    participant D as nqptp-rs daemon
    participant SK as SHM /kitchen
    participant SF as SHM /foyer

    CK->>D: "/kitchen T 192.168.1.10"
    CF->>D: "/foyer T 192.168.1.20"
    D->>SK: publish kitchen timing
    D->>SF: publish foyer timing

    CF->>D: "/foyer T" (clear foyer timing)
    D->>SF: write zeroed master data
    Note over D,SK: /kitchen untouched
```

---

## State diagram: per-client SHM lifecycle

```mermaid
stateDiagram-v2
    [*] --> UnseenClient
    UnseenClient --> SegmentOpen: first control frame with /client
    SegmentOpen --> TimingConfigured: T <peers>
    TimingConfigured --> Active: B
    Active --> Inactive: E or T
    Inactive --> Active: B
    TimingConfigured --> TimingCleared: T (no peers)
    TimingCleared --> TimingConfigured: T <peers>
    SegmentOpen --> Removed: remove_client/remove_all_clients
    TimingConfigured --> Removed: remove_client/remove_all_clients
    Active --> Removed: remove_client/remove_all_clients
    Inactive --> Removed: remove_client/remove_all_clients
```

---

## Operational notes

- SHM naming must be valid and bounded (no nested path separators).
- Client and clock-table limits are enforced in state handling.
- SHM ABI stability is critical; changes require explicit versioning and compatibility review.
