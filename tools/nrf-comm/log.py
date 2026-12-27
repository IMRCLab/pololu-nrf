#!/usr/bin/env python3
"""Records every connected node and sniffer dongle into one CSV file.

Finds the dongles by their USB ID (0x1209:0x0001), reads all of them at the same
time and writes one row per frame event. Stop with Ctrl+C (or use --duration).

Rows:
  TX       a node sent a test frame (sent=1) or dropped it, channel busy (sent=0);
           unicast: on air `tries` times, acked=1 if the ACK came back, 0 if not
  RX       a node received a test frame addressed to it (unicast or broadcast)
  SNIFF    the sniffer saw a test frame (seq = its sequence number)
  ACK      the sniffer saw an ACK for the frame with sequence number `seq`
  DROPPED  the sniffer lost `n` frames (its USB queue was full)
"""

import argparse
import csv
import queue
import re
import threading
import time

import serial
from serial.tools import list_ports

USB_ID = (0x1209, 0x0001)
# Right after the port opens, a dongle sends the events it queued while no program was
# connected: old frames with wrong timestamps. Everything in this time is dropped
STALE_S = 0.1
FIELDS = ["time", "device", "event", "src", "dst", "n", "seq", "attempts", "sent", "tries", "acked", "lqi"]

# Node:    TX src=0x3a7c dst=0xffff n=12 attempts=1 sent
#          TX src=0x3a7c dst=0x91e0 n=13 attempts=2 sent tries=2 acked   (unicast, or noack)
#          RX src=0x3a7c dst=0xffff n=12 lqi=187
NODE_LINE = re.compile(
    r"(?P<event>TX|RX) src=0x(?P<src>[0-9a-f]{4}) dst=0x(?P<dst>[0-9a-f]{4}) n=(?P<n>\d+)"
    r"(?: attempts=(?P<attempts>\d+) (?P<result>sent|busy)"
    r"(?: tries=(?P<tries>\d+) (?P<ack>acked|noack))?)?"
    r"(?: lqi=(?P<lqi>\d+))?"
)
# Sniffer: DATA lqi=187 seq=12 dst=0x91e0 src=0x3a7c ackreq payload=0c000000  (ackreq optional)
#          ACK lqi=187 seq=12
#          DROPPED 3
SNIFFER_LINE = re.compile(
    r"DATA lqi=(?P<lqi>\d+) seq=(?P<seq>\d+) dst=0x(?P<dst>[0-9a-f]{4}) src=0x(?P<src>[0-9a-f]{4})"
    r"(?: ackreq)? payload=(?P<payload>[0-9a-f]*)"
)
ACK_LINE = re.compile(r"ACK lqi=(?P<lqi>\d+) seq=(?P<seq>\d+)")
DROPPED_LINE = re.compile(r"DROPPED (?P<n>\d+)")


def parse(line):
    """One CSV row (without time/device) for a frame event, None for anything else."""
    if m := NODE_LINE.fullmatch(line):
        result = m["result"]
        return {
            "event": m["event"],
            "src": m["src"],
            "dst": m["dst"],
            "n": int(m["n"]),
            "seq": "",
            "attempts": m["attempts"] or "",
            "sent": "" if result is None else int(result == "sent"),
            "tries": m["tries"] or "",
            "acked": "" if m["ack"] is None else int(m["ack"] == "acked"),
            "lqi": m["lqi"] or "",
        }
    # Test frames carry the counter n as the first 4 payload bytes (little-endian)
    if (m := SNIFFER_LINE.fullmatch(line)) and len(m["payload"]) >= 8:
        return {
            "event": "SNIFF",
            "src": m["src"],
            "dst": m["dst"],
            "n": int.from_bytes(bytes.fromhex(m["payload"][:8]), "little"),
            "seq": int(m["seq"]),
            "attempts": "",
            "sent": "",
            "tries": "",
            "acked": "",
            "lqi": m["lqi"],
        }
    if m := ACK_LINE.fullmatch(line):
        empty = dict.fromkeys(["src", "dst", "n", "attempts", "sent", "tries", "acked"], "")
        return {"event": "ACK", **empty, "seq": int(m["seq"]), "lqi": m["lqi"]}
    if m := DROPPED_LINE.fullmatch(line):
        empty = dict.fromkeys(["src", "dst", "seq", "attempts", "sent", "tries", "acked", "lqi"], "")
        return {"event": "DROPPED", **empty, "n": int(m["n"])}
    return None


def find_dongles():
    """(port, device name) of every dongle: 'sniffer', or a node's address like '3a7c'."""
    dongles = []
    for port in list_ports.comports():
        if (port.vid, port.pid) != USB_ID:
            continue
        name = "sniffer" if "sniffer" in (port.product or "") else port.serial_number
        dongles.append((port.device, name))
    return dongles


def read_port(port, device, start, rows, stop):
    """Reads lines from one dongle into `rows` until `stop` is set (within the read timeout)."""
    with serial.Serial(port, timeout=1) as ser:
        opened = time.monotonic()
        pending = b""  # incomplete last line
        while not stop.is_set():
            # Read everything that is waiting at once: readline() reads byte by byte
            # and can't keep up with a few hundred lines/s
            pending += ser.read(ser.in_waiting or 1)
            *lines, pending = pending.split(b"\n")
            if time.monotonic() - opened < STALE_S:
                continue
            now = round(time.monotonic() - start, 4)
            for line in lines:
                if row := parse(line.decode(errors="replace").strip()):
                    rows.put({"time": now, "device": device, **row})
        # A freshly plugged-in port echoes received bytes until pyserial makes it raw. The
        # nodes never read them, and closing waits (up to 30 s) until they are sent: drop them
        ser.reset_output_buffer()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("-o", "--out", default=time.strftime("run-%Y%m%d-%H%M%S.csv"))
    parser.add_argument("-d", "--duration", type=float, help="stop after this many seconds")
    args = parser.parse_args()

    dongles = find_dongles()
    if not dongles:
        raise SystemExit("no dongles found (USB ID 1209:0001)")
    for port, device in dongles:
        print(f"{port}: {device}")

    start = time.monotonic()
    rows = queue.Queue()
    stop = threading.Event()
    threads = [
        threading.Thread(target=read_port, args=(port, device, start, rows, stop), daemon=True)
        for port, device in dongles
    ]
    for thread in threads:
        thread.start()

    count = 0
    last_print = 0.0
    with open(args.out, "w", newline="") as f:
        writer = csv.DictWriter(f, FIELDS)
        writer.writeheader()
        try:
            while args.duration is None or time.monotonic() - start < args.duration:
                try:
                    writer.writerow(rows.get(timeout=0.5))
                    count += 1
                except queue.Empty:
                    pass
                # Printing every row would slow down the loop
                if time.monotonic() - last_print > 0.5:
                    print(f"\r{count} events", end="", flush=True)
                    last_print = time.monotonic()
        except KeyboardInterrupt:
            pass
    # Stop the readers and close the ports before exiting: Python can hang at exit
    # while daemon threads are still inside a serial read
    stop.set()
    for thread in threads:
        thread.join()
    print(f"\nwrote {args.out}")


if __name__ == "__main__":
    main()
