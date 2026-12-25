#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TEST_DIR="$(mktemp -d)"
DB_PATH="${TEST_DIR}/telemetry.db"
LOG_PATH="${TEST_DIR}/gateway.log"
GATEWAY_PID=""
API_URL="http://127.0.0.1:8080"
METRICS_URL="http://127.0.0.1:9090/metrics"

cleanup() {
    local exit_code=$?
    trap - EXIT

    if [[ -n "${GATEWAY_PID}" ]] && kill -0 "${GATEWAY_PID}" 2>/dev/null; then
        kill -TERM "${GATEWAY_PID}" 2>/dev/null || true
        wait "${GATEWAY_PID}" 2>/dev/null || true
    fi

    if [[ "${exit_code}" -ne 0 && -f "${LOG_PATH}" ]]; then
        echo "[ERROR] Gateway log:" >&2
        cat "${LOG_PATH}" >&2
    fi

    rm -rf "${TEST_DIR}"
    exit "${exit_code}"
}
trap cleanup EXIT

cd "${ROOT_DIR}"

echo "[1/5] Building gateway binary..."
cargo build -p gateway

echo "[2/5] Starting gateway with an isolated SQLite database..."
TELEMETRY_DB_PATH="${DB_PATH}" target/debug/gateway >"${LOG_PATH}" 2>&1 &
GATEWAY_PID=$!

ready=0
for _ in {1..40}; do
    if ! kill -0 "${GATEWAY_PID}" 2>/dev/null; then
        break
    fi
    if curl -fsS "${API_URL}/api/fleet" >/dev/null 2>&1 \
        && curl -fsS "${METRICS_URL}" >/dev/null 2>&1 \
        && [[ -f "${DB_PATH}" ]]; then
        ready=1
        break
    fi
    sleep 0.25
done

if [[ "${ready}" -ne 1 ]]; then
    echo "[ERROR] Gateway did not become ready on ports 8080 and 9090." >&2
    exit 1
fi

echo "[3/5] Checking fleet API and dispatching commands..."
curl -fsS "${API_URL}/api/fleet" | python3 -c '
import json, sys
snapshot = json.load(sys.stdin)
assert isinstance(snapshot.get("published"), int), snapshot
assert isinstance(snapshot.get("buffered"), int), snapshot
'

for command in \
    '{"action":"charge","kw":25}' \
    '{"action":"discharge","kw":25}' \
    '{"action":"stop"}' \
    '{"action":"clear_fault"}'; do
    status="$(curl -sS -o /dev/null -w '%{http_code}' \
        -H 'Content-Type: application/json' \
        --data "${command}" "${API_URL}/api/command")"
    if [[ "${status}" != "202" ]]; then
        echo "[ERROR] Command ${command} returned HTTP ${status}, expected 202." >&2
        exit 1
    fi
done

commands_ok=0
for _ in {1..20}; do
    metrics="$(curl -fsS "${METRICS_URL}")"
    if grep -Fq 'gateway_commands_dispatched_total{action="charge"} 1' <<<"${metrics}" \
        && grep -Fq 'gateway_commands_dispatched_total{action="discharge"} 1' <<<"${metrics}" \
        && grep -Fq 'gateway_commands_dispatched_total{action="stop"} 1' <<<"${metrics}" \
        && grep -Fq 'gateway_commands_dispatched_total{action="clear_fault"} 1' <<<"${metrics}"; then
        commands_ok=1
        break
    fi
    sleep 0.25
done
if [[ "${commands_ok}" -ne 1 ]]; then
    echo "[ERROR] Command dispatch metrics were not recorded." >&2
    exit 1
fi

echo "[4/5] Waiting for telemetry to be buffered during an offline uplink cycle..."
buffered=0
for _ in {1..40}; do
    if python3 - "${DB_PATH}" >/dev/null 2>&1 <<'PY'
import sqlite3
import sys

with sqlite3.connect(sys.argv[1]) as connection:
    count = connection.execute("SELECT COUNT(*) FROM telemetry_buffer").fetchone()[0]
    raise SystemExit(0 if count > 0 else 1)
PY
    then
        buffered=1
        break
    fi
    sleep 0.25
done
if [[ "${buffered}" -ne 1 ]]; then
    echo "[ERROR] Gateway did not buffer telemetry in SQLite." >&2
    exit 1
fi

echo "[5/5] Checking telemetry metrics and decoding buffered frames..."
metrics="$(curl -fsS "${METRICS_URL}")"
grep -q '^asset_read_duration_count ' <<<"${metrics}"
python3 tests/integration/inspect_telemetry.py --require-rows "${DB_PATH}"

echo "[PASS] Gateway API, command dispatch, metrics, and SQLite buffering verified."
