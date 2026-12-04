#!/usr/bin/env python3
"""Prints a 3pi+ 2040 log file (LOG.BIN from the robot's USB drive) as CSV.

Usage: read_log.py LOG.BIN [more files ...] > log.csv

Columns: file, time since boot in s, record kind, value.
The format is described in fw-rp2040/src/logger.rs.
"""

import struct
import sys

MAGIC = b"3PIL"
HEADER = struct.Struct("<4sHH")  # magic, version, reserved
RECORD = struct.Struct("<IBB")  # time in ms, kind, payload length
VERSION = 2
END = 0xFF  # kind of erased flash: the log ends here


def battery(payload):
    (millivolts,) = struct.unpack("<H", payload)
    return f"{millivolts / 1000:.3f}"


# Record kind: (name, payload decoder)
KINDS = {
    1: ("battery_V", battery),
}


def records(f):
    """Yields (time in s, kind name, value) for each record in the open file `f`.

    Reads sequentially and stops at the first erased record: LOG.BIN is 13 MiB,
    but only the part the last run wrote is read from the drive.
    """
    header = f.read(HEADER.size)
    if len(header) < HEADER.size:
        raise ValueError("not a 3pi+ 2040 log file")
    magic, version, _ = HEADER.unpack(header)
    if magic != MAGIC:
        raise ValueError("not a 3pi+ 2040 log file")
    if version != VERSION:
        raise ValueError(f"unsupported log version {version}")

    while True:
        record = f.read(RECORD.size)
        if len(record) < RECORD.size:
            return  # end of the file (full log)
        time_ms, kind, length = RECORD.unpack(record)
        if kind == END:
            return
        payload = f.read(length)
        if len(payload) < length:
            print("warning: incomplete record at the end", file=sys.stderr)
            return
        name, decode = KINDS.get(kind, (f"kind{kind}", bytes.hex))
        try:
            value = decode(payload)
        except struct.error:
            value = payload.hex()
        yield time_ms / 1000, name, value


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    print("file,time_s,kind,value")
    for path in sys.argv[1:]:
        # Large buffer: few, big reads from the USB drive
        with open(path, "rb", buffering=64 * 1024) as f:
            try:
                for time_s, kind, value in records(f):
                    print(f"{path},{time_s:.3f},{kind},{value}")
            except (ValueError, struct.error) as e:
                print(f"{path}: {e}", file=sys.stderr)


if __name__ == "__main__":
    main()
