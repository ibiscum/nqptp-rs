# systemd service examples

This folder contains example files for running `nqptp-rs` as a Linux system service.
The example has not yet been verified as an installed service against a live hardware PTP client.

## Files

- [nqptp-rs.service](./nqptp-rs.service): systemd unit example.
- [nqptp-rs.env](./nqptp-rs.env): optional environment file example for CLI flags.
- [mock-live-client.sh](./mock-live-client.sh): local UDP mock client for a running service.
- [ARM64 Docker systemd test](./container/README.md): isolated service verification.

## Example installation

1. Install the binary:
   - `/usr/local/sbin/nqptp-rs`
2. Install unit and env files:
   - `sudo install -D -m 0644 docs/systemd/nqptp-rs.service /etc/systemd/system/nqptp-rs.service`
   - `sudo install -D -m 0644 docs/systemd/nqptp-rs.env /etc/default/nqptp-rs`
3. Create service account:
   - `sudo useradd --system --user-group --no-create-home --shell /usr/sbin/nologin nqptp`
4. Enable and start:
   - `sudo systemctl daemon-reload`
   - `sudo systemctl enable --now nqptp-rs.service`
5. Check status/logs:
   - `sudo systemctl status nqptp-rs.service`
   - `sudo journalctl -u nqptp-rs.service -f`

## Mock client verification against a live service

This validates control/PTP ingress and SHM publication/clear against an installed
service using loopback UDP packets.

1. Make the helper executable:
   - `chmod +x docs/systemd/mock-live-client.sh`
2. Run it:
   - `docs/systemd/mock-live-client.sh`
3. Optional live logs (separate terminal):
   - `sudo journalctl -u nqptp-rs.service -f`

Expected result: the script reports a non-zero master clock publication and then a
zeroed value after a timing-clear control command.

## Notes

- The unit is Linux/systemd-oriented, aligned with the project Linux validation scope.
- The unit grants only `CAP_NET_BIND_SERVICE` for binding privileged UDP ports.
- Set `NQPTP_ARGS=-vvv` in `/etc/default/nqptp-rs` for per-datagram diagnostics.
  `-h` and `-V` print information and exit rather than start the service.
- The service needs access to `/dev/shm` and a non-loopback interface MAC address for
  wake-up Announce packets. Existing SHM objects must be writable by the service account.
