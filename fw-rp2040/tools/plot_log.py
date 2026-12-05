#!/usr/bin/env python3
"""Plots a 3pi+ 2040 log file (LOG.BIN from the robot's USB drive).

Usage: plot_log.py LOG.BIN [-o plot.png] [--edition standard|turtle|hyper]
                    [--counts-per-rev N] [--window-ms MS]

Top: histogram of the intervals between consecutive motor entries (how well
the log period is held; log scale, so rare long gaps stay visible), and the
battery voltage over time.
Below: applied PWM and the wheels' angular velocity over time, left and right
motor in separate columns, to compare how well the PWM matches the wheel
speed. The velocity is the change of the encoder count over a centered time
window (--window-ms), converted with the encoder counts per wheel revolution
of the robot's edition.
Bottom: angular velocity against PWM for each wheel, split by whether the PWM
was increasing or decreasing: shows the dead band, the slope and any
hysteresis (the two directions forming separate branches).
Without -o, the plot opens in a window.

Needs matplotlib (pip install matplotlib).
"""

import argparse
import bisect
import math
import statistics
import sys

import matplotlib.pyplot as plt

import read_log

# Reference palette, in its fixed order: series 1 (blue) for PWM, 2 (orange)
# for velocity, 3 (aqua) and 4 (yellow) for increasing and decreasing PWM
PWM_COLOR = "#2a78d6"
VELOCITY_COLOR = "#eb6834"
INCREASING_COLOR = "#1baf7a"
DECREASING_COLOR = "#eda100"
SURFACE = "#fcfcfb"
INK = "#0b0b0b"
INK_SECONDARY = "#52514e"
GRID = "#e4e3df"

# Encoder counts per wheel revolution: 12 counts per motor revolution (both
# edges of both channels) times the gear ratio. Standard: Pololu's figure for
# the 29.86:1 motors; Turtle and Hyper: nominal 75:1 and 15:1 ratios.
COUNTS_PER_REV = {"standard": 358.3, "turtle": 900.0, "hyper": 180.0}


# Applied PWM in the log: 10000 = full duty
PWM_FULL = 10000


def load(path):
    """Returns the log's motors and battery columns (see read_log.load), PWM
    scaled to -1..1 and the battery voltage to V."""
    log = read_log.load(path)
    motors, battery = log.get("motors"), log.get("battery")
    if motors is None:
        raise ValueError("the log has no motors event")
    for side in ("pwm_left", "pwm_right"):
        motors[side] = [p / PWM_FULL for p in motors[side]]
    if battery is not None:
        battery["voltage"] = [mv / 1000 for mv in battery["voltage_mv"]]
    return motors, battery


def angular_velocity(times, counts, window, counts_per_rev):
    """Wheel angular velocity in rad/s at each entry: change of the count
    between the first and last entry within +-window/2 (centered, so it is
    not delayed relative to the PWM). NaN where the window holds no time span.
    """
    radians_per_count = 2 * math.pi / counts_per_rev
    velocity = []
    for t in times:
        first = bisect.bisect_left(times, t - window / 2)
        last = bisect.bisect_right(times, t + window / 2) - 1
        span = times[last] - times[first]
        if span <= 0:
            velocity.append(math.nan)
        else:
            velocity.append((counts[last] - counts[first]) / span * radians_per_count)
    return velocity


def pwm_direction(pwm):
    """+1 where the PWM was increasing, -1 where decreasing: the sign of the
    last change up to each entry (the first change for entries before it).
    """
    direction = []
    last = 0
    for previous, current in zip([pwm[0]] + pwm, pwm):
        if current != previous:
            last = 1 if current > previous else -1
        direction.append(last)
    first = next((d for d in direction if d != 0), 1)
    return [d or first for d in direction]


def plot_scatter(ax, pwm, velocity, title):
    direction = pwm_direction(pwm)
    for sign, color, label in ((1, INCREASING_COLOR, "PWM increasing"),
                               (-1, DECREASING_COLOR, "PWM decreasing")):
        points = [(p, v) for p, v, d in zip(pwm, velocity, direction)
                  if d == sign and not math.isnan(v)]
        if points:
            xs, ys = zip(*points)
            # Many points: small, rasterized so the file stays small
            ax.scatter(xs, ys, s=4, color=color, linewidths=0, label=label, rasterized=True)
    ax.set_title(title, fontsize=11, loc="left")
    ax.set_xlabel("PWM duty cycle (-1 to 1)")
    ax.set_ylabel("angular velocity (rad/s)")
    legend = ax.legend(loc="upper left", frameon=False, fontsize=9, markerscale=3)
    for text in legend.get_texts():
        text.set_color(INK_SECONDARY)
    style(ax)


def style(ax):
    ax.set_facecolor(SURFACE)
    ax.grid(True, color=GRID, linewidth=0.8)
    ax.set_axisbelow(True)
    for side in ("top", "right"):
        ax.spines[side].set_visible(False)
    for side in ("left", "bottom"):
        ax.spines[side].set_color(INK_SECONDARY)
    ax.tick_params(colors=INK_SECONDARY, labelsize=9)
    ax.title.set_color(INK)
    ax.xaxis.label.set_color(INK_SECONDARY)
    ax.yaxis.label.set_color(INK_SECONDARY)


def plot_intervals(ax, times):
    intervals = [(b - a) * 1000 for a, b in zip(times, times[1:])]
    if not intervals:
        ax.text(0.5, 0.5, "fewer than 2 entries", ha="center", va="center",
                transform=ax.transAxes, color=INK_SECONDARY)
        style(ax)
        return
    # 0.1 ms bins (timestamps are in us)
    low, high = math.floor(min(intervals) * 10), math.ceil(max(intervals) * 10)
    bins = [b / 10 for b in range(low, max(high, low + 1) + 1)]
    ax.hist(intervals, bins=bins, color=PWM_COLOR, edgecolor=SURFACE, linewidth=0.5)
    ax.set_yscale("log")
    # Below 1, so that an interval seen only once still shows as a bar
    ax.set_ylim(bottom=0.5)
    median = statistics.median(intervals)
    ax.axvline(median, color=INK_SECONDARY, linewidth=1, linestyle="--")
    ax.annotate(f"median {median:.2f} ms", (median, 1), xycoords=("data", "axes fraction"),
                xytext=(4, -4), textcoords="offset points", va="top",
                color=INK_SECONDARY, fontsize=9)
    ax.set_title(f"Intervals between motor entries  (n = {len(intervals) + 1}, "
                 f"median {median:.2f} ms, max {max(intervals):.2f} ms)", fontsize=11, loc="left")
    ax.set_xlabel("interval (ms)")
    ax.set_ylabel("entries (log scale)")
    style(ax)


def plot_battery(ax, battery):
    if not battery or not battery["time"]:
        ax.text(0.5, 0.5, "no battery entries", ha="center", va="center",
                transform=ax.transAxes, color=INK_SECONDARY)
        ax.set_title("Battery voltage", fontsize=11, loc="left")
        style(ax)
        return
    voltage = battery["voltage"]
    ax.plot(battery["time"], voltage, color=INK_SECONDARY, linewidth=1.5,
            marker="o", markersize=3)
    ax.set_title(f"Battery voltage  (last {voltage[-1]:.2f} V)", fontsize=11, loc="left")
    ax.set_xlabel("time since boot (s)")
    ax.set_ylabel("V")
    style(ax)


def plot_series(ax, times, values, color, title, ylabel):
    ax.plot(times, values, color=color, linewidth=1.5)
    ax.set_title(title, fontsize=11, loc="left")
    ax.set_ylabel(ylabel)
    style(ax)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("log", help="LOG.BIN")
    parser.add_argument("-o", "--output", help="save to this file (e.g. plot.png) instead of showing")
    parser.add_argument("--edition", choices=COUNTS_PER_REV, default="standard",
                        help="3pi+ 2040 edition, for the encoder counts per wheel revolution "
                        "(default: standard)")
    parser.add_argument("--counts-per-rev", type=float,
                        help="encoder counts per wheel revolution (overrides --edition)")
    parser.add_argument("--window-ms", type=float, default=50,
                        help="time window for the velocity, in ms (default: 50); "
                        "shorter shows faster changes but more count quantization")
    args = parser.parse_args()
    counts_per_rev = args.counts_per_rev or COUNTS_PER_REV[args.edition]
    window = args.window_ms / 1000

    try:
        motors, battery = load(args.log)
    except (OSError, ValueError) as e:
        sys.exit(f"{args.log}: {e}")
    times = motors["time"]
    if not times:
        sys.exit(f"{args.log}: no motor entries")
    pwm_left, pwm_right = motors["pwm_left"], motors["pwm_right"]
    encoder_left, encoder_right = motors["encoder_left"], motors["encoder_right"]

    fig = plt.figure(figsize=(12, 13), facecolor=SURFACE, layout="constrained")
    grid = fig.add_gridspec(4, 2, height_ratios=[1, 1, 1, 1.4])
    plot_intervals(fig.add_subplot(grid[0, 0]), times)
    plot_battery(fig.add_subplot(grid[0, 1]), battery)

    pwm_ax_left = fig.add_subplot(grid[1, 0])
    pwm_ax_right = fig.add_subplot(grid[1, 1], sharex=pwm_ax_left, sharey=pwm_ax_left)
    velocity_ax_left = fig.add_subplot(grid[2, 0], sharex=pwm_ax_left)
    velocity_ax_right = fig.add_subplot(grid[2, 1], sharex=pwm_ax_left,
                                        sharey=velocity_ax_left)

    plot_series(pwm_ax_left, times, pwm_left, PWM_COLOR, "Left motor: PWM", "duty cycle (-1 to 1)")
    plot_series(pwm_ax_right, times, pwm_right, PWM_COLOR, "Right motor: PWM", "duty cycle (-1 to 1)")
    scatter_ax_left = fig.add_subplot(grid[3, 0])
    scatter_ax_right = fig.add_subplot(grid[3, 1], sharex=scatter_ax_left,
                                       sharey=scatter_ax_left)

    velocity_note = f"({counts_per_rev:g} counts/rev, {args.window_ms:g} ms window)"
    for ax, scatter_ax, side, pwm, counts in (
        (velocity_ax_left, scatter_ax_left, "Left", pwm_left, encoder_left),
        (velocity_ax_right, scatter_ax_right, "Right", pwm_right, encoder_right),
    ):
        velocity = angular_velocity(times, counts, window, counts_per_rev)
        plot_series(ax, times, velocity, VELOCITY_COLOR,
                    f"{side} wheel: angular velocity  {velocity_note}", "rad/s")
        ax.set_xlabel("time since boot (s)")
        plot_scatter(scatter_ax, pwm, velocity, f"{side} wheel: angular velocity vs. PWM")
    pwm_ax_left.set_ylim(-1.05, 1.05)

    if args.output:
        fig.savefig(args.output, dpi=120)
    else:
        plt.show()


if __name__ == "__main__":
    main()
