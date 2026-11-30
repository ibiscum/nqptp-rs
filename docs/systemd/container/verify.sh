#!/bin/sh
set -eu

unit=nqptp-rs.service

diagnostics() {
    status=$?
    if [ "$status" -ne 0 ]; then
        echo "Verification failed; service status and journal follow:" >&2
        systemctl status "$unit" --no-pager >&2 || true
        journalctl -u "$unit" --no-pager -n 100 >&2 || true
    fi
}
trap diagnostics EXIT

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

wait_for_systemd() {
    count=0
    while ! systemctl show --property=Version --value >/dev/null 2>&1; do
        count=$((count + 1))
        [ "$count" -lt 60 ] || fail "systemd did not become available"
        sleep 1
    done
}

wait_for_active() {
    count=0
    while [ "$(systemctl show "$unit" -p ActiveState --value)" != active ]; do
        count=$((count + 1))
        [ "$count" -lt 30 ] || fail "service did not become active"
        sleep 1
    done
}

wait_for_exec() {
    count=0
    while :; do
        pid=$(systemctl show "$unit" -p MainPID --value)
        if [ "$pid" -gt 0 ] && [ -r "/proc/$pid/cmdline" ] \
            && tr '\000' '\n' < "/proc/$pid/cmdline" | grep -Fx -- '-vvv' >/dev/null; then
            return
        fi
        count=$((count + 1))
        [ "$count" -lt 30 ] || fail "service executable did not start"
        sleep 1
    done
}

wait_for_journal() {
    journal_pid=$1
    message=$2
    count=0
    while ! journalctl -u "$unit" "_PID=$journal_pid" -o cat --no-pager \
        | grep -F "$message" >/dev/null; do
        count=$((count + 1))
        [ "$count" -lt 30 ] || fail "journal message not found for PID $journal_pid: $message"
        sleep 1
    done
}

wait_for_sockets() {
    count=0
    while :; do
        sockets=$(ss -H -uln)
        if printf '%s\n' "$sockets" | awk '
            $4 == "127.0.0.1:9000" { control = 1 }
            $4 == "0.0.0.0:319" { v4event = 1 }
            $4 == "0.0.0.0:320" { v4general = 1 }
            $4 == "[::]:319" { v6event = 1 }
            $4 == "[::]:320" { v6general = 1 }
            END { exit !(control && v4event && v4general && v6event && v6general) }
        '; then
            return
        fi
        count=$((count + 1))
        [ "$count" -lt 30 ] || fail "expected UDP socket bindings not found"
        sleep 1
    done
}

check_process() {
    pid=$(systemctl show "$unit" -p MainPID --value)
    [ "$pid" -gt 0 ] || fail "service has no main process"
    expected_uid=$(id -u nqptp)
    actual_uids=$(awk '/^Uid:/ {print $2, $3, $4, $5}' "/proc/$pid/status")
    [ "$actual_uids" = "$expected_uid $expected_uid $expected_uid $expected_uid" ] \
        || fail "service UIDs are $actual_uids, expected $expected_uid"
    expected_gid=$(id -g nqptp)
    actual_gids=$(awk '/^Gid:/ {print $2, $3, $4, $5}' "/proc/$pid/status")
    [ "$actual_gids" = "$expected_gid $expected_gid $expected_gid $expected_gid" ] \
        || fail "service GIDs are $actual_gids, expected $expected_gid"
    caps=$(awk '/^CapEff:/ {print $2}' "/proc/$pid/status")
    [ "$((0x$caps))" -eq 1024 ] || fail "effective capabilities are $caps, expected only CAP_NET_BIND_SERVICE"
    no_new_privs=$(awk '/^NoNewPrivs:/ {print $2}' "/proc/$pid/status")
    [ "$no_new_privs" = 1 ] || fail "NoNewPrivileges is not enabled"
    tr '\000' '\n' < "/proc/$pid/cmdline" | grep -Fx -- '-vvv' >/dev/null \
        || fail "configured -vvv argument was not passed"
}

[ "$(uname -m)" = aarch64 ] || fail "container must run on ARM64"
file /usr/local/sbin/nqptp-rs | grep -F 'ARM aarch64' >/dev/null \
    || fail "mounted executable is not an ARM64 ELF binary"
/usr/local/sbin/nqptp-rs -V
grep -Fx 'NQPTP_ARGS=-vvv' /etc/default/nqptp-rs >/dev/null \
    || fail "test environment configuration is missing"

wait_for_systemd
systemctl daemon-reload
systemctl stop "$unit"
systemctl reset-failed
systemctl start "$unit"
wait_for_active
wait_for_exec
check_process
first_pid=$pid
first_restarts=$(systemctl show "$unit" -p NRestarts --value)
echo "PASS: startup, environment, service UID, capability and NoNewPrivileges"

wait_for_journal "$first_pid" 'listening on 5 UDP sockets'
wait_for_sockets
echo "PASS: startup message recorded in journal"

systemctl kill --kill-whom=main --signal=SIGKILL "$unit"
count=0
while :; do
    restarts=$(systemctl show "$unit" -p NRestarts --value)
    pid=$(systemctl show "$unit" -p MainPID --value)
    state=$(systemctl show "$unit" -p ActiveState --value)
    if [ "$restarts" -gt "$first_restarts" ] && [ "$pid" -gt 0 ] \
        && [ "$pid" != "$first_pid" ] && [ "$state" = active ]; then
        break
    fi
    count=$((count + 1))
    [ "$count" -lt 30 ] || fail "service did not restart after failure"
    sleep 1
done
wait_for_exec
check_process
restarted_pid=$pid
wait_for_journal "$restarted_pid" 'listening on 5 UDP sockets'
echo "PASS: Restart=on-failure restarted the service"

systemctl stop "$unit"
[ "$(systemctl show "$unit" -p ActiveState --value)" = inactive ] \
    || fail "service did not stop"
[ "$(systemctl show "$unit" -p ExecMainStatus --value)" = 0 ] \
    || fail "service did not exit successfully"
wait_for_journal "$restarted_pid" 'nqptp-rs: stopped'
echo "PASS: systemd stop and clean exit"
