#!/usr/bin/env python3
"""Plots delivery, loss and channel access statistics of a run recorded by log.py.

Every frame a node sent (TX ... sent) is expected at:
  - the sniffer (it hears everything),
  - for broadcast: every other node,
  - for unicast: the destination node.
A link is one sender -> receiver pair, split into broadcast and unicast.
Frames dropped because the channel was busy never went on air: they are not
expected anywhere, the channel access plot shows how many there were.

Saves <run>.png next to the CSV and prints a summary.
"""

import argparse
import csv
from collections import Counter, defaultdict
from pathlib import Path

import matplotlib
import matplotlib.pyplot as plt

BROADCAST = "ffff"
BIN_S = 5.0  # time resolution of the delivery-over-time plot
# Frames sent this close to the start or end of a run are ignored: a receiver's port
# may not have been open yet, or the run stopped before it logged the frame
MARGIN_S = 1.0
MAX_ATTEMPTS = 5  # 1 + MAX_RETRIES in csma.rs


def load(path):
    with open(path, newline="") as f:
        return list(csv.DictReader(f))


def analyze(rows):
    nodes = sorted({r["device"] for r in rows if r["device"] != "sniffer"})
    has_sniffer = any(r["device"] == "sniffer" for r in rows)
    end = float(rows[-1]["time"])

    # (src, n) -> (dst, time) of every frame that went on air
    sent = {}
    # node -> Counter of attempts, for sent and dropped (busy) frames
    attempts = {node: {"sent": Counter(), "busy": Counter()} for node in nodes}
    for r in rows:
        if r["event"] != "TX":
            continue
        result = "sent" if r["sent"] == "1" else "busy"
        attempts[r["device"]][result][int(r["attempts"])] += 1
        if result == "sent":
            sent[(r["src"], int(r["n"]))] = (r["dst"], float(r["time"]))

    # receiver -> Counter of (src, n) it got. Node RX lines only exist for frames to it
    received = defaultdict(Counter)
    for r in rows:
        if r["event"] in ("RX", "SNIFF"):
            received[r["device"]][(r["src"], int(r["n"]))] += 1

    # link (src, receiver, kind) -> list of (time, delivered) for every expected frame
    links = defaultdict(list)
    for (src, n), (dst, t) in sent.items():
        if not MARGIN_S <= t <= end - MARGIN_S:
            continue
        kind = "broadcast" if dst == BROADCAST else "unicast"
        receivers = [node for node in nodes if node != src and (dst == BROADCAST or dst == node)]
        if has_sniffer:
            receivers.append("sniffer")
        for receiver in receivers:
            links[(src, receiver, kind)].append((t, received[receiver][(src, n)] > 0))

    duplicates = {receiver: sum(c - 1 for c in got.values() if c > 1) for receiver, got in received.items()}
    return nodes, links, attempts, duplicates


def summary(links, attempts, duplicates):
    print(f"{'link':<32} {'expected':>8} {'received':>8} {'lost':>6} {'delivery':>9}")
    for (src, receiver, kind), frames in sorted(links.items()):
        got = sum(delivered for _, delivered in frames)
        name = f"{src} -> {receiver} ({kind})"
        print(f"{name:<32} {len(frames):>8} {got:>8} {len(frames) - got:>6} {got / len(frames):>9.1%}")
    print()
    for node, counts in attempts.items():
        sent, busy = sum(counts["sent"].values()), sum(counts["busy"].values())
        retried = sum(c for a, c in counts["sent"].items() if a > 1)
        print(f"{node}: {sent} sent ({retried} needed a retry), {busy} not sent (channel busy)")
    for receiver, count in sorted(duplicates.items()):
        print(f"{receiver}: {count} duplicate frames")


def plot(nodes, links, attempts, duplicates, title):
    fig, ((ax_rate, ax_time), (ax_attempts, ax_dup)) = plt.subplots(2, 2, figsize=(14, 9))
    fig.suptitle(title)
    names = {key: f"{key[0]}→{key[1]}\n{key[2]}" for key in links}
    keys = sorted(links)

    # Delivery rate per link
    rates = [sum(d for _, d in links[k]) / len(links[k]) for k in keys]
    bars = ax_rate.bar([names[k] for k in keys], rates, color=["C0" if k[2] == "broadcast" else "C1" for k in keys])
    ax_rate.bar_label(bars, labels=[f"{r:.1%}" for r in rates])
    ax_rate.set_ylim(0, 1.1)
    ax_rate.set_ylabel("delivered / sent")
    ax_rate.set_title("Delivery rate per link (blue: broadcast, orange: unicast)")
    ax_rate.tick_params(axis="x", labelsize=7)

    # Delivery rate over time
    for k in keys:
        bins = defaultdict(list)
        for t, delivered in links[k]:
            bins[int(t // BIN_S)].append(delivered)
        xs = sorted(bins)
        ax_time.plot([x * BIN_S for x in xs], [sum(bins[x]) / len(bins[x]) for x in xs],
                     marker=".", label=names[k].replace("\n", " "))
    ax_time.set_ylim(0, 1.05)
    ax_time.set_xlabel("time [s]")
    ax_time.set_ylabel(f"delivery rate ({BIN_S:.0f} s bins)")
    ax_time.set_title("Delivery rate over time")
    ax_time.legend(fontsize=7)

    # CCA attempts per frame: sent vs dropped
    width = 0.8 / max(len(nodes), 1)
    for i, node in enumerate(nodes):
        counts = attempts[node]
        xs = range(1, MAX_ATTEMPTS + 1)
        offsets = [x + (i - (len(nodes) - 1) / 2) * width for x in xs]
        sent, busy = sum(counts["sent"].values()), sum(counts["busy"].values())
        ax_attempts.bar(offsets, [counts["sent"][x] for x in xs], width, label=f"{node} sent ({sent})", color=f"C{i}")
        ax_attempts.bar(offsets, [counts["busy"][x] for x in xs], width, bottom=[counts["sent"][x] for x in xs],
                        label=f"{node} not sent, busy ({busy})", color=f"C{i}", hatch="//", alpha=0.5)
    ax_attempts.set_yscale("log")
    ax_attempts.set_ylim(bottom=0.8)
    ax_attempts.set_xticks(range(1, MAX_ATTEMPTS + 1))
    ax_attempts.set_xlabel("channel checks (CCA) per frame")
    ax_attempts.set_ylabel("frames")
    ax_attempts.set_title("Channel access: 1 = clear on first try")
    ax_attempts.legend(fontsize=7)

    # Lost and duplicate frames per receiver
    receivers = sorted({k[1] for k in keys})
    lost = [sum(1 for k in keys if k[1] == r for _, d in links[k] if not d) for r in receivers]
    dups = [duplicates.get(r, 0) for r in receivers]
    xs = range(len(receivers))
    ax_dup.bar([x - 0.2 for x in xs], lost, 0.4, label="lost", color="C3")
    ax_dup.bar([x + 0.2 for x in xs], dups, 0.4, label="duplicate", color="C4")
    ax_dup.set_xticks(list(xs), receivers)
    ax_dup.set_ylabel("frames")
    ax_dup.set_title("Lost and duplicate frames per receiver")
    ax_dup.legend()

    fig.tight_layout()
    return fig


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("csv", type=Path, help="run recorded by log.py")
    parser.add_argument("--show", action="store_true", help="also open a window")
    args = parser.parse_args()

    # Draw without a GUI unless a window is wanted (the Qt backend can crash on some desktops)
    if not args.show:
        matplotlib.use("Agg")

    nodes, links, attempts, duplicates = analyze(load(args.csv))
    if not links:
        raise SystemExit("no sent frames in this run")
    summary(links, attempts, duplicates)

    fig = plot(nodes, links, attempts, duplicates, args.csv.name)
    out = args.csv.with_suffix(".png")
    fig.savefig(out, dpi=120)
    print(f"\nsaved {out}")
    if args.show:
        plt.show()


if __name__ == "__main__":
    main()
