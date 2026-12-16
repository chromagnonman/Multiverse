#!/usr/bin/env bash
set -euo pipefail

echo "[1/3] Cleaning Cargo target/ artifacts..."
if [[ -f "Cargo.toml" ]]; then
    cargo clean
fi

echo "[2/3] Tearing down Docker Compose stack & pruning unused images/volumes..."
if command -v docker >/dev/null 2>&1; then
    docker compose down -v 2>/dev/null || true
    docker system prune -a --volumes -f
fi

echo "[3/3] Removing temporary SQLite verification files..."
rm -f /tmp/verse_verify.db /tmp/verse_verify.db-wal /tmp/verse_verify.db-shm

echo "Cleanup complete."
