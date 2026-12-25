#!/usr/bin/env python3
import argparse
import sqlite3
import struct
from functools import reduce
from operator import xor

FRAME_FMT = ">2sBBHhhBB"  # magic(2s), ver(B), asset_id(B), volt(H), curr(h), temp(h), soc(B), csum(B)
FRAME_LEN = struct.calcsize(FRAME_FMT)


def verify_and_decode(blob: bytes) -> dict:
    if len(blob) != FRAME_LEN:
        raise ValueError(f"Expected {FRAME_LEN} bytes, got {len(blob)}")

    expected_csum = reduce(xor, blob[:-1], 0)
    magic, ver, asset_id, volt_mv, curr_ma, temp_deci_c, soc, actual_csum = struct.unpack(
        FRAME_FMT, blob
    )

    if magic != b"VT" or ver != 1:
        raise ValueError(f"Bad header/version: {magic!r} v{ver}")
    if expected_csum != actual_csum:
        raise ValueError(
            f"Checksum mismatch: expected {expected_csum:#04x}, got {actual_csum:#04x}"
        )

    return {
        "asset_id": asset_id,
        "voltage_v": volt_mv / 1000.0,
        "current_a": curr_ma / 1000.0,
        "temp_c": temp_deci_c / 10.0,
        "soc_percent": soc,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Inspect and validate buffered telemetry frames.")
    parser.add_argument("database", help="Path to the gateway SQLite database")
    parser.add_argument(
        "--require-rows",
        action="store_true",
        help="Fail if the telemetry buffer is empty",
    )
    args = parser.parse_args()

    with sqlite3.connect(args.database) as conn:
        rows = conn.execute(
            "SELECT id, recorded_at, payload FROM telemetry_buffer ORDER BY id ASC LIMIT 10"
        ).fetchall()

    if args.require_rows and not rows:
        raise SystemExit("No buffered telemetry frames found.")

    print(f"Decoded {len(rows)} buffered frame(s) from {args.database}:")
    for row_id, recorded_at, payload in rows:
        decoded = verify_and_decode(payload)
        print(f"  row={row_id} ts={recorded_at} -> {decoded}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
