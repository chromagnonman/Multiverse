#!/usr/bin/env bash
set -euo pipefail

METRICS_URL="${METRICS_URL:-http://localhost:9090/metrics}"
DB_PATH="${DB_PATH:-/tmp/verse_verify.db}"
GATEWAY_PID=""

cleanup() {
    if [[ -n "${GATEWAY_PID}" ]] && kill -0 "${GATEWAY_PID}" 2>/dev/null; then
        echo "[INFO] Sending SIGTERM to gateway (PID ${GATEWAY_PID})..."
        kill -TERM "${GATEWAY_PID}"
        wait "${GATEWAY_PID}" || true
    fi
}
trap cleanup EXIT

echo "[1/4] Building gateway binary..."
cargo build -p gateway

echo "[2/4] Starting gateway with TELEMETRY_DB_PATH=${DB_PATH}..."
rm -f "${DB_PATH}" "${DB_PATH}-wal" "${DB_PATH}-shm"
TELEMETRY_DB_PATH="${DB_PATH}" cargo run -p gateway &
GATEWAY_PID=$!

# Wait for metrics endpoint to become ready
for _ in {1..20}; do
    if curl -fsS "${METRICS_URL}" >/dev/null 2>&1; then
        break
    fi
    sleep 0.25
done

echo "[3/4] Scraping Prometheus metrics..."
curl -fsS "${METRICS_URL}" | grep -E "^(telemetry_published_total|asset_read_duration)" || true

# Let the gateway run across an offline cycle (~4 seconds) so SQLite buffers frames
sleep 4

echo "[4/4] Inspecting SQLite WAL buffer via sqlite3 CLI..."
sqlite3 "${DB_PATH}" <<'SQL'
.headers on
.mode column
PRAGMA journal_mode;
SELECT COUNT(*) AS buffered_rows FROM telemetry_buffer;
SELECT id, asset_id, recorded_at, length(payload) AS bytes, hex(payload) AS hex_frame
FROM telemetry_buffer
ORDER BY id ASC
LIMIT 5;
SQL
