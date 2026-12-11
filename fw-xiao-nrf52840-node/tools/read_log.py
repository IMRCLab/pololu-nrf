#!/usr/bin/env python3
"""Prints a log file (LOG.BIN from the XIAO's or the 3pi+ 2040's USB drive) as CSV.

Usage: read_log.py LOG.BIN [more files ...] > log.csv

Columns: file, time since boot in s, event, variable, value: one row per
logged variable. The log describes its event types and their variables in its
header, so this works whatever the firmware logs. The format is described in
fw-xiao-nrf52840-node/src/storage/logger.rs; the 3pi+ 2040 (fw-rp2040, branch
usb-msc) writes the same format with another magic.
"""

import struct
import sys
from dataclasses import dataclass

MAGICS = (b"XNRF", b"RPOL")  # XIAO nRF52840, 3pi+ 2040
HEADER = struct.Struct("<4sHB")  # magic, version, number of event types
VERSION = 1
ENTRY = struct.Struct("<BI")  # event id, time since boot in us (wraps)
END = 0xFF  # event id of erased flash: the log ends here
TIME_WRAP = 1 << 32  # the entry time wraps every 2^32 us (71.6 minutes)


@dataclass
class Event:
    id: int
    name: str
    variables: list  # variable names, in payload order
    payload: struct.Struct


def read_string(f):
    data = bytearray()
    while (byte := f.read(1)) not in (b"\0", b""):
        data += byte
    if not byte:
        raise ValueError("log header ends early")
    return data.decode()


def read_byte(f):
    data = f.read(1)
    if not data:
        raise ValueError("log header ends early")
    return data[0]


def read_header(f):
    """Reads the header of the open file `f`; returns {event id: Event}."""
    header = f.read(HEADER.size)
    if len(header) < HEADER.size:
        raise ValueError("not a log file")
    magic, version, count = HEADER.unpack(header)
    if magic not in MAGICS:
        raise ValueError("not a log file")
    if version != VERSION:
        raise ValueError(f"unsupported log version {version} (this reads {VERSION})")

    events = {}
    for _ in range(count):
        event_id = read_byte(f)
        name = read_string(f)
        names, types = [], ""
        for _ in range(read_byte(f)):
            variable = read_string(f)  # name(T)
            if len(variable) < 4 or variable[-3] != "(" or variable[-1] != ")":
                raise ValueError(f"bad variable {variable!r} of event {name}")
            names.append(variable[:-3])
            types += variable[-2]
        try:
            payload = struct.Struct("<" + types)
        except struct.error:
            raise ValueError(f"unknown variable type in event {name}: {types}") from None
        events[event_id] = Event(event_id, name, names, payload)
    return events


def parse(f):
    """Yields (Event, time in us, values) for each entry in the open file `f`.

    Reads sequentially and stops at the first erased entry: only the part of
    LOG.BIN the last run wrote is read from the drive. The stored time wraps
    every 2^32 us; it is unwrapped here (assuming no gap between entries is
    that long: the firmwares log some event at least every second).
    """
    events = read_header(f)
    wraps = 0
    last = 0
    while True:
        entry = f.read(ENTRY.size)
        if len(entry) < ENTRY.size:
            return  # end of the file (full log)
        event_id, time_us = ENTRY.unpack(entry)
        if event_id == END:
            return
        if time_us < last:
            wraps += 1
        last = time_us
        time_us += wraps * TIME_WRAP
        event = events.get(event_id)
        if event is None:
            raise ValueError(f"unknown event id {event_id} (corrupt log?)")
        payload = f.read(event.payload.size)
        if len(payload) < event.payload.size:
            print("warning: incomplete entry at the end", file=sys.stderr)
            return
        yield event, time_us, event.payload.unpack(payload)


def load(path):
    """Reads a log into columns: {event name: {"time": [s], variable: [values]}}.

    Every event type of the header is present, also without entries.
    """
    with open_log(path) as f:
        events = read_header(f)
        f.seek(0)
        columns = {
            e.name: {"time": [], **{v: [] for v in e.variables}} for e in events.values()
        }
        for event, time_us, values in parse(f):
            event_columns = columns[event.name]
            event_columns["time"].append(time_us / 1e6)
            for name, value in zip(event.variables, values):
                event_columns[name].append(value)
    return columns


def open_log(path):
    # Large buffer: few, big reads from the USB drive
    return open(path, "rb", buffering=64 * 1024)


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    print("file,time_s,event,variable,value")
    for path in sys.argv[1:]:
        try:
            with open_log(path) as f:
                for event, time_us, values in parse(f):
                    for name, value in zip(event.variables, values):
                        text = f"{value:g}" if isinstance(value, float) else value
                        print(f"{path},{time_us / 1e6:.6f},{event.name},{name},{text}")
        except (OSError, ValueError) as e:
            print(f"{path}: {e}", file=sys.stderr)


if __name__ == "__main__":
    main()
