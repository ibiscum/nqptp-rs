#!/usr/bin/env bash
set -euo pipefail

CONTROL_HOST="${CONTROL_HOST:-127.0.0.1}"
CONTROL_PORT="${CONTROL_PORT:-9000}"
PTP_HOST="${PTP_HOST:-127.0.0.1}"
PTP_PORT="${PTP_PORT:-320}"
CLIENT_IFACE="${CLIENT_IFACE:-/live-mock-${USER:-user}-$$}"
SHM_PATH="${SHM_PATH:-/dev/shm/${CLIENT_IFACE#/}}"

if ! command -v xxd >/dev/null 2>&1; then
  echo "xxd is required but not found in PATH" >&2
  exit 1
fi

send_control() {
  local message="$1"
  printf '%s' "$message" >"/dev/udp/${CONTROL_HOST}/${CONTROL_PORT}"
}

send_ptp_hex() {
  local hex_payload="$1"
  printf '%s' "$hex_payload" | xxd -r -p >"/dev/udp/${PTP_HOST}/${PTP_PORT}"
}

read_master_clock_hex() {
  if [[ ! -f "${SHM_PATH}" ]]; then
    return 1
  fi
  dd if="${SHM_PATH}" bs=1 skip=8 count=8 2>/dev/null | xxd -p -c 8
}

wait_for_master_clock() {
  local expected="$1"
  local tries=0
  while (( tries < 50 )); do
    local value
    if value="$(read_master_clock_hex 2>/dev/null)"; then
      if [[ "${expected}" == "nonzero" ]]; then
        if [[ "${value}" != "0000000000000000" ]]; then
          echo "${value}"
          return 0
        fi
      elif [[ "${value}" == "${expected}" ]]; then
        echo "${value}"
        return 0
      fi
    fi
    sleep 0.1
    tries=$((tries + 1))
  done
  return 1
}

cleanup() {
  send_control "${CLIENT_IFACE} T" || true
}
trap cleanup EXIT

echo "Configuring live service client ${CLIENT_IFACE}"
send_control "${CLIENT_IFACE} T ${PTP_HOST}"
send_control "${CLIENT_IFACE} B"
sleep 0.05

# Announce packet (64 bytes): source clock 0x0102030405060708, grandmaster 0x8877665544332211
announce_hex="1b020040000000000000000000000000000000000102030405060708000100090000"
announce_hex+="00000000000000000000000000f811223344f888776655443322110001a0"
send_ptp_hex "${announce_hex}"

# Sync packet (44 bytes): seq=7 correction=+1ns timestamp=100s+0ns
sync_hex="1002002c000000000000000000010000000000000102030405060708000100070000"
sync_hex+="00000000006400000000"
send_ptp_hex "${sync_hex}"

# Follow-up packet (44 bytes): seq=7 correction=+2ns timestamp=101s+9ns
follow_up_hex="1802002c000000000000000000020000000000000102030405060708000100070000"
follow_up_hex+="00000000006500000009"
send_ptp_hex "${follow_up_hex}"

published_hex="$(wait_for_master_clock nonzero)" || {
  echo "Timed out waiting for SHM publication at ${SHM_PATH}" >&2
  exit 1
}
echo "Published master clock bytes: ${published_hex}"

send_control "${CLIENT_IFACE} T"
cleared_hex="$(wait_for_master_clock 0000000000000000)" || {
  echo "Timed out waiting for SHM clear at ${SHM_PATH}" >&2
  exit 1
}
echo "Cleared master clock bytes: ${cleared_hex}"
echo "Mock live-client verification succeeded."
