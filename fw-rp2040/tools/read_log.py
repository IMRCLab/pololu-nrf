#!/usr/bin/env python3
"""Prints a 3pi+ 2040 log file (LOGnnn.BIN from the robot's USB drive) as CSV.

Usage: read_log.py LOG001.BIN [LOG002.BIN ...] > log.csv

Columns: file, time since boot in s, record kind, value.
The format is described in fw-rp2040/src/logger.rs.
"""

import struct
import sys

MAGIC = b"3PIL"
HEADER = struct.Struct("<4sHH")  # magic, version, reserved
RECORD = struct.Struct("<IBB")  # time in ms, kind, payload length


def battery(payload):
    (millivolts,) = struct.unpack("<H", payload)
    return f"{millivolts / 1000:.3f}"


# Record kind: (name, payload decoder)
KINDS = {
    1: ("battery_V", battery),
}


def records(data):
    """Yields (time in s, kind name, value) for each record in `data`."""
    magic, version, _ = HEADER.unpack_from(data)
    if magic != MAGIC:
        raise ValueError("not a 3pi+ 2040 log file")
    if version != 1:
        raise ValueError(f"unsupported log version {version}")

    pos = HEADER.size
    while pos + RECORD.size <= len(data):
        time_ms, kind, length = RECORD.unpack_from(data, pos)
        payload = data[pos + RECORD.size : pos + RECORD.size + length]
        if len(payload) < length:
            break  # cut off by a power-off before the last flush
        pos += RECORD.size + length
        name, decode = KINDS.get(kind, (f"kind{kind}", bytes.hex))
        try:
            value = decode(payload)
        except struct.error:
            value = payload.hex()
        yield time_ms / 1000, name, value
    if pos < len(data):
        print(f"warning: {len(data) - pos} bytes of an incomplete record at the end",
              file=sys.stderr)


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    print("file,time_s,kind,value")
    for path in sys.argv[1:]:
        with open(path, "rb") as f:
            data = f.read()
        try:
            for time_s, kind, value in records(data):
                print(f"{path},{time_s:.3f},{kind},{value}")
        except (ValueError, struct.error) as e:
            print(f"{path}: {e}", file=sys.stderr)


if __name__ == "__main__":
    main()
