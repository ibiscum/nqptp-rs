# Testing the daemon

These instructions cover Linux testing without installing a service on the
host. Run commands from the repository root.

## 1. Unit and component tests

### Prerequisites

- Rust and Cargo, with the project dependencies available.
- A C compiler (`cc`, `gcc`, or `clang`) for the cross-language ABI test.
- IPv4 and IPv6 loopback networking, and permission to create files in the
  shared-memory directory (`/dev/shm` by default).

Run the complete local validation:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo check
```

For focused investigation, these commands run the indicated subsets:

```sh
cargo test --lib ptp::tests
cargo test --lib timing::tests
cargo test --lib state::tests
cargo test --lib daemon::tests
cargo test --test regression_harness
cargo test --test shm_integration --test shm_abi_cross_language
```

The test runner must report zero failures. The cross-language ABI test fails if
no C compiler is available; it compiles and runs small C programs to read and
write the Rust-created SHM layout. It uses a locally defined C layout, not the
reference project's headers.

### Coverage and limits

| Area | Examples of checks |
|---|---|
| CLI and control | Options, malformed commands, control transitions and client limits |
| PTP | Announce and Follow_Up parsing, Sync pairing, malformed packets, bounded pending-Sync storage |
| Timing | Correction conversion, overflow, smoothing, grandmaster changes and publication gating |
| Recovery | Silent-clock thresholds, bounded retries, follow-up resets and an outgoing wake-up Announce packet |
| SHM | Layout and version, ordered copies, clearing, client isolation and C/Rust interoperability |
| Networking and runtime | IPv4/IPv6 binds, socket errors, UDP dispatch, announced grandmaster and per-client SHM clearing |

`cargo test --lib` includes socket and filesystem component tests as well as
pure unit tests. Tests use loopback or ephemeral ports; some create temporary
SHM files. The regression harness includes direct calls to `DaemonRuntime`;
those tests do **not** start the executable or systemd.

## 2. Executable integration smoke test

This manual test starts the actual binary with `-vvv` in a new Linux user and
network namespace. It enables loopback only, sends control and synthetic PTP
datagrams, checks the resulting SHM data, clears it, and requests shutdown with
SIGTERM. Its private SHM directory prevents it from modifying existing
`/dev/shm` objects; the network namespace prevents it from binding the host's
PTP/control ports.

### Prerequisites

- `cargo build`, `unshare` from util-linux, `ip` from iproute2 and Node.js.
- A Linux system permitting unprivileged user and network namespaces. The
  namespace must support IPv4 and IPv6 loopback.
- No installed daemon, systemd service, or root password is required. If
  namespace creation or bringing loopback up is denied, the test cannot run in
  this form; use an isolated Linux VM rather than binding production host ports.

First build the executable:

```sh
cargo build
```

Then run this complete block from the repository root:

<!-- executable-smoke-start -->
```sh
unshare --user --map-root-user --net sh -c \
  'ip link set lo up && exec node - "$1"' sh "$PWD/target/debug/nqptp-rs" <<'NODE'
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const dgram = require('node:dgram');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'nqptp-rs-smoke-'));
const client = `smoke-${process.pid}`;
const shmPath = path.join(directory, client);
const daemon = spawn(process.argv[2], ['-vvv'], {
  env: { ...process.env, NQPTP_SHM_DIRECTORY: directory },
});
const socket = dgram.createSocket('udp4');
let logs = '';
let exited = false;
daemon.stderr.on('data', data => { logs += data.toString(); });
const exit = new Promise((resolve, reject) => {
  daemon.once('error', reject);
  daemon.once('exit', (code, signal) => {
    exited = true;
    resolve({ code, signal });
  });
});
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const send = (packet, port) => new Promise((resolve, reject) => {
  socket.send(packet, port, '127.0.0.1', error => error ? reject(error) : resolve());
});
async function waitFor(description, check) {
  for (let i = 0; i < 250; i++) {
    if (check()) return;
    if (exited) throw new Error(`daemon exited while waiting for ${description}`);
    await sleep(20);
  }
  throw new Error(`timed out waiting for ${description}`);
}
function masterId() {
  if (!fs.existsSync(shmPath)) return null;
  const data = fs.readFileSync(shmPath);
  if (data.length < 88) return null;
  return os.endianness() === 'LE' ? data.readBigUInt64LE(8) : data.readBigUInt64BE(8);
}
function copiesMatch() {
  if (!fs.existsSync(shmPath)) return false;
  const data = fs.readFileSync(shmPath);
  return data.length >= 88 && data.subarray(8, 48).equals(data.subarray(48, 88));
}
function waitForExit() {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('timed out waiting for SIGTERM')), 5000);
    exit.then(result => { clearTimeout(timer); resolve(result); },
              error => { clearTimeout(timer); reject(error); });
  });
}
async function main() {
  try {
    await waitFor('startup', () => logs.includes('listening on 5 UDP sockets'));
    await send(Buffer.from(`/${client} T 127.0.0.1`), 9000);
    await send(Buffer.from(`/${client} B`), 9000);
    await waitFor('client SHM', () => fs.existsSync(shmPath) && fs.statSync(shmPath).size >= 88);

    const source = 0x0102030405060708n;
    const grandmaster = 0x1122334455667788n;
    const announce = Buffer.alloc(64);
    announce[0] = 0x1b;
    announce[1] = 2;
    announce.writeUInt16BE(64, 2);
    announce.writeBigUInt64BE(source, 20);
    announce.writeBigUInt64BE(grandmaster, 53);
    const sync = Buffer.alloc(44);
    sync[0] = 0x10;
    sync[1] = 2;
    sync.writeUInt16BE(44, 2);
    sync.writeBigUInt64BE(source, 20);
    sync.writeUInt16BE(7, 30);
    const followUp = Buffer.from(sync);
    followUp[0] = 0x18;
    await send(announce, 320);
    await sleep(50);
    await send(sync, 319);
    await sleep(50);
    await send(followUp, 320);
    await waitFor('grandmaster publication', () => masterId() === grandmaster && copiesMatch());
    const data = fs.readFileSync(shmPath);
    const version = os.endianness() === 'LE' ? data.readUInt16LE(0) : data.readUInt16BE(0);
    assert.equal(version, 11);
    assert.deepEqual(data.subarray(8, 48), data.subarray(48, 88));

    await send(Buffer.from(`/${client} T`), 9000);
    await waitFor('SHM clear', () => masterId() === 0n && copiesMatch());
    daemon.kill('SIGTERM');
    assert.deepEqual(await waitForExit(), { code: 0, signal: null });
    assert.equal(fs.existsSync(shmPath), false);
    assert.match(logs, /received .* bytes/);
    console.log('PASS: UDP control/PTP, SHM, logging, and SIGTERM');
  } finally {
    if (!exited) {
      daemon.kill('SIGKILL');
      await exit;
    }
    socket.close();
    if (fs.existsSync(shmPath)) fs.unlinkSync(shmPath);
    fs.rmdirSync(directory);
  }
}
main().catch(error => {
  console.error(error);
  console.error(logs);
  process.exitCode = 1;
});
NODE
```
<!-- executable-smoke-end -->

### Expected results

- The command prints `PASS: UDP control/PTP, SHM, logging, and SIGTERM` and
  exits successfully.
- The daemon binds its five planned sockets in the isolated namespace. Control
  messages create the test SHM object and activate timing.
- Announce, Sync and Follow_Up publish the announced grandmaster, with SHM
  version 11 and matching main and secondary records. A `T` control message
  clears the master ID.
- Verbose diagnostics are observed, SIGTERM produces exit status zero, and the
  daemon removes its SHM file. The harness removes its temporary directory.

This is a manual smoke test, not yet part of `cargo test`. Its synthetic
packets do not establish timing accuracy, wake-up behavior against real clocks,
or compatibility with a live reference client. It also does not exercise the
systemd unit, service account, systemd restart policy, or journal integration.

## 3. Systemd service test in an ARM64 Docker container

This test runs the example service under systemd inside a Docker container,
using the host-compiled executable. It does not install a host service.

**The container is privileged and is not a security boundary.** Run it only on
a trusted Docker host with trusted binaries and test files. It uses a private
network and cgroup namespace and read-only mounts, but privileged access still
exposes host kernel resources and devices.

### Prerequisites

- An ARM64 Linux host (`uname -m` reports `aarch64`) with Docker Engine,
  Docker Compose, cgroup v2, and permission to run privileged containers.
- Internet access to build the Debian image and install its packages.
- Rust and Cargo to build the ARM64 executable. The executable's dynamic
  libraries and glibc requirements must be compatible with Debian trixie.
- IPv4 and IPv6 loopback support in the container. Rootless Docker, nested
  containers or restrictive host policies may prevent systemd from starting.

### Start and verify

From the repository root:

```sh
cargo build
export NQPTP_BINARY="$(pwd)/target/debug/nqptp-rs"
export COMPOSE_PROJECT_NAME="nqptp-test-$(id -u)-$$"

docker compose -f docs/systemd/container/compose.yaml build
docker compose -f docs/systemd/container/compose.yaml up -d
docker compose -f docs/systemd/container/compose.yaml exec -T \
  systemd-test /bin/sh /usr/local/libexec/nqptp-rs-verify
```

`NQPTP_BINARY` may instead be an absolute path to another compatible ARM64
binary visible to the Docker daemon host. Keep both exported variables and the
same shell for inspection and cleanup; the project name isolates this test's
Docker resources.

The verifier exits zero and prints `PASS` lines after checking startup,
`NQPTP_ARGS=-vvv`, the service user/group, capability and `NoNewPrivileges`,
UDP socket bindings, journal output, restart after SIGKILL, and clean stop.
It intentionally kills the test service process once to verify
`Restart=on-failure`.

To inspect the journal or troubleshoot a failed container startup:

```sh
docker compose -f docs/systemd/container/compose.yaml exec -T \
  systemd-test journalctl -u nqptp-rs.service --no-pager
docker compose -f docs/systemd/container/compose.yaml logs systemd-test
```

When finished, including after a failure, remove the test container:

```sh
docker compose -f docs/systemd/container/compose.yaml down
```

The journal is temporary and disappears with the container; `down` leaves the
built image. This test has no external network and does not verify a real PTP
peer, timing accuracy, or all host systemd security behavior. For detailed
security notes and test checks, see the [container guide](./systemd/container/README.md).

## 4. Design and testability notes

- `src/main.rs` is intentionally thin and delegates to [run](/opt/data/nqptp-rs/src/daemon.rs:396).
- Runtime logic lives in library modules under [src/](/opt/data/nqptp-rs/src), so most behavior is testable with `cargo test` without requiring systemd.
- `systemd` notifications are isolated behind [SystemdNotifier](/opt/data/nqptp-rs/src/systemd_notify.rs:4).
  - If `NOTIFY_SOCKET` is not set, notifications no-op.
  - If it is set, runtime publishes `READY=1`, `STATUS=...`, periodic `WATCHDOG=1`, and `STOPPING=1`.
  - Notification transport is unit-tested with a temporary Unix datagram socket.

### Planned enhancements

- Add integration tests for binary-level notify protocol using `env!("CARGO_BIN_EXE_nqptp-rs")` plus a temporary `NOTIFY_SOCKET`.
- Evaluate socket-activation coverage (`LISTEN_FDS`/`LISTEN_PID`) when/if activation support is implemented.
- Add `systemd-analyze verify` checks in CI for the unit file.
