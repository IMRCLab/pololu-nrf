#!/usr/bin/env python3
"""Prints a 3pi+ 2040 log file (LOG.BIN from the robot's USB drive) as CSV.

Usage: read_log.py LOG.BIN [more files ...] > log.csv

Columns: file, time since boot in s, quantity, value. Records with several
values (motors) give one row per value, all with the same time:
pwm_left/pwm_right (applied duty cycle, -1 to 1, sign = direction) and
encoder_left/encoder_right (counts since boot).
The format is described in fw-rp2040/src/logger.rs. plot_log.py uses this
module to plot a log.
"""

import struct
import sys

MAGIC = b"3PIL"
HEADER = struct.Struct("<4sHH")  # magic, version, reserved
RECORD = struct.Struct("<IBB")  # time in ms, kind, payload length
VERSION = 2
END = 0xFF  # kind of erased flash: the log ends here

KIND_BATTERY = 1
KIND_MOTORS = 2
PWM_FULL = 10000  # duty cycle unit in the log: 10000 = full duty
MOTORS = struct.Struct("<hhii")  # pwm left, right, encoder left, right


def parse(f):
    """Yields (time in ms, kind, payload) for each record in the open file `f`.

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
        yield time_ms, kind, payload


def decode(kind, payload):
    """Returns [(quantity, value), ...] for a record; None for unknown kinds."""
    try:
        if kind == KIND_BATTERY:
            (millivolts,) = struct.unpack("<H", payload)
            return [("battery_V", millivolts / 1000)]
        if kind == KIND_MOTORS:
            pwm_left, pwm_right, encoder_left, encoder_right = MOTORS.unpack(payload)
            return [
                ("pwm_left", pwm_left / PWM_FULL),
                ("pwm_right", pwm_right / PWM_FULL),
                ("encoder_left", encoder_left),
                ("encoder_right", encoder_right),
            ]
    except struct.error:
        pass
    return None


def records(f):
    """Yields (time in s, quantity, value as text) for each value in `f`."""
    for time_ms, kind, payload in parse(f):
        values = decode(kind, payload)
        if values is None:
            yield time_ms / 1000, f"kind{kind}", payload.hex()
            continue
        for quantity, value in values:
            text = f"{value:.4f}" if isinstance(value, float) else str(value)
            yield time_ms / 1000, quantity, text


def open_log(path):
    # Large buffer: few, big reads from the USB drive
    return open(path, "rb", buffering=64 * 1024)


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    print("file,time_s,quantity,value")
    for path in sys.argv[1:]:
        with open_log(path) as f:
            try:
                for time_s, quantity, value in records(f):
                    print(f"{path},{time_s:.3f},{quantity},{value}")
            except (ValueError, struct.error) as e:
                print(f"{path}: {e}", file=sys.stderr)


if __name__ == "__main__":
    main()
