# ARM64 systemd service test in Docker

This Compose setup runs systemd as PID 1 in an ARM64 Debian container and tests
the actual [example unit](../nqptp-rs.service) with a binary compiled on the
host. It does not install or start a service on the Docker host.

## Security and isolation

**The container is privileged.** A privileged container has broad access to the
host kernel and devices and is not a security boundary. Run this only on a
trusted Docker host with a trusted image, binary and test files. Docker daemon
access itself is effectively administrative access to the host.

The test uses a private network namespace (`network_mode: none`), a private
cgroup namespace and temporary runtime directories. The binary, example unit,
test environment and verifier are mounted read-only. No host network, Docker
socket, or host cgroup filesystem is explicitly mounted. Privilege still
exposes host resources through the container runtime; these measures do not
make it safe to run untrusted code.

## Prerequisites

- An ARM64 Linux Docker host with Docker Engine and Docker Compose, cgroup v2,
  and permission to build images and start privileged containers.
- Internet access for building the Debian image and installing its packages.
- A compiled ARM64 Linux `nqptp-rs` executable. For example, from the repository
  root run `cargo build`. Its dynamic libraries and glibc requirements must be
  compatible with Debian trixie in the container; rebuilding on a compatible
  system or using a compatible static build may be necessary.
- Docker must support private cgroup namespaces and the container must support
  IPv4 and IPv6 loopback. Hosts using rootless Docker, nested containers, or
  restrictive security policy may not allow systemd to start.

Check `uname -m` on the host: the intended result is `aarch64`. Do not point the
binary variable at a production executable that must remain unchanged while
testing; this setup executes the binary and kills its test process once.

## Run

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

The variable `NQPTP_BINARY` must be an absolute path visible to the Docker
daemon host. Set it to a release binary instead if desired. Compose rejects a
missing path rather than creating one. `COMPOSE_PROJECT_NAME` isolates the
test's container and image names; keep the same shell and variable values for
inspection and cleanup.

The verifier prints `PASS` lines and exits zero only after checking:

1. The mounted executable is an ARM64 ELF and its version command runs.
2. Systemd starts the unit; the configured `NQPTP_ARGS=-vvv` reaches the
   service process.
3. The process runs with the `nqptp` user and group IDs, only
   `CAP_NET_BIND_SERVICE` in its effective capability set, and
   `NoNewPrivileges` enabled.
4. The service binds the IPv4 and IPv6 PTP ports and IPv4 localhost control port,
   and its startup message appears in the journal for that process.
5. Killing the main process with SIGKILL causes `Restart=on-failure` to start a
   new process; the restart counter advances and the new process logs startup.
6. `systemctl stop` produces a successful exit and the process logs shutdown.

`Type=simple` can report a service as active before the executable is ready, so
the verifier also waits for its command line, sockets and journal entry. The
test's [environment file](./nqptp-rs.env) is separate from the install
example and deliberately sets `-vvv` so startup and shutdown are logged.

To inspect the unit journal while the container exists:

```sh
docker compose -f docs/systemd/container/compose.yaml exec -T \
  systemd-test journalctl -u nqptp-rs.service --no-pager
```

When finished, including after a failed test, remove only this Compose project:

```sh
docker compose -f docs/systemd/container/compose.yaml down
```

The journal is temporary and disappears with the container. `down` does not
remove the built image. On failure, the verifier prints the unit status and
recent journal entries. If systemd itself cannot start, inspect container output
with `docker compose -f docs/systemd/container/compose.yaml logs systemd-test`.

## Limits

This verifies the example unit on this container's systemd and Docker
configuration, not every host systemd security directive or production kernel
policy. The container has no external network, so it does not test a real PTP
peer, wake-up traffic, timing accuracy, or interaction with a live reference
client. The process capability check does not prove that privileged-port access
would fail without the capability on every Docker host.
