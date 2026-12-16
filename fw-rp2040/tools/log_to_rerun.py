#!/usr/bin/env python3
"""Converts a 3pi+ 2040 log file (LOG.BIN) into a Rerun recording (.rrd).

Usage: log_to_rerun.py LOG.BIN [-o log.rrd] [--view]

Needs the Rerun SDK (`pip install rerun-sdk`); view the result with
`rerun log.rrd`. Every logged variable becomes a time series at
`/<event>/<variable>`, on the timeline `time` (time since boot). Like
read_log.py, this works whatever the firmware logs: the log describes its
events in its header. Variables named `<name>_left`/`<name>_right` (or
`_x`/`_y`/`_z`) share a plot.
"""

import argparse
import sys
from pathlib import Path

import numpy as np
import rerun as rr
import rerun.blueprint as rrb

import read_log

TIMELINE = "time"
# Variables with these suffixes are plotted together, e.g. pwm_left and pwm_right
GROUP_SUFFIXES = ("_left", "_right", "_x", "_y", "_z")


def group_name(variable):
    for suffix in GROUP_SUFFIXES:
        if variable.endswith(suffix):
            return variable[: -len(suffix)]
    return variable


def blueprint(columns):
    """One tab per event, with one plot per variable group."""
    tabs = []
    for event, event_columns in columns.items():
        groups = {}
        for variable in event_columns:
            if variable != "time":
                groups.setdefault(group_name(variable), []).append(f"/{event}/{variable}")
        views = [
            rrb.TimeSeriesView(name=f"{event}: {group}", origin=f"/{event}", contents=paths)
            for group, paths in groups.items()
        ]
        if views:
            tabs.append(rrb.Vertical(*views, name=event))
    return rrb.Blueprint(rrb.Tabs(*tabs), collapse_panels=True)


def convert(columns, recording):
    for event, event_columns in columns.items():
        times = np.asarray(event_columns["time"], dtype=np.float64)
        if len(times) == 0:
            continue
        for variable, values in event_columns.items():
            if variable == "time":
                continue
            rr.send_columns(
                f"/{event}/{variable}",
                indexes=[rr.TimeColumn(TIMELINE, duration=times)],
                columns=rr.Scalars.columns(scalars=np.asarray(values, dtype=np.float64)),
                recording=recording,
            )
        # Legend names: the variable names
        for variable in event_columns:
            if variable != "time":
                rr.log(
                    f"/{event}/{variable}",
                    rr.SeriesLines(names=variable),
                    static=True,
                    recording=recording,
                )


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("log", type=Path, help="log file (LOG.BIN)")
    parser.add_argument("-o", "--output", type=Path, help="output .rrd (default: next to the log)")
    parser.add_argument("--view", action="store_true", help="open the Rerun viewer instead of saving")
    args = parser.parse_args()

    try:
        columns = read_log.load(args.log)
    except (OSError, ValueError) as e:
        sys.exit(f"{args.log}: {e}")

    recording = rr.RecordingStream("pololu_3pi_2040_log")
    plan = blueprint(columns)
    if args.view:
        recording.spawn(default_blueprint=plan)
    else:
        output = args.output or args.log.with_suffix(".rrd")
        recording.save(output, default_blueprint=plan)
    convert(columns, recording)
    recording.flush()

    entries = sum(len(c["time"]) for c in columns.values())
    if not args.view:
        print(f"{entries} entries -> {output}")


if __name__ == "__main__":
    main()
