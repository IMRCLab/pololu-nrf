#!/usr/bin/env python3
"""Shows the ToF distances of a connected node as a live color map: red = near, blue = far.

Finds the node by its USB ID (0x1209:0x0001). Gray cells have no valid distance.
The picture is what the sensor sees: its zones start at the top right of the scene.
Close the window to stop.
"""

import argparse
import time

import matplotlib.pyplot as plt
import numpy as np
import serial
from serial.tools import list_ports

USB_ID = (0x1209, 0x0001)
SIDE = 8  # zones per row and column


def find_node():
    for port in list_ports.comports():
        if (port.vid, port.pid) == USB_ID:
            return port.device
    raise SystemExit("no node found (USB ID 1209:0001)")


def parse(block):
    """Distances in mm (nan = not valid) from one block of text, None if it is incomplete."""
    rows = [line.split() for line in block.decode(errors="replace").splitlines()]
    if [len(row) for row in rows] != [SIDE] * SIDE:
        return None
    try:
        return np.array([[np.nan if v == "-" else float(v) for v in row] for row in rows])
    except ValueError:
        return None


class Map:
    def __init__(self, max_mm):
        self.max_mm = max_mm
        self.fig, self.ax = plt.subplots(figsize=(7, 6))
        cmap = plt.get_cmap("RdYlBu").with_extremes(bad="lightgray")
        self.image = self.ax.imshow(np.full((SIDE, SIDE), np.nan), cmap=cmap, vmin=0, vmax=max_mm)
        self.fig.colorbar(self.image, label="distance (mm)", extend="max")
        self.ax.set(xticks=[], yticks=[])
        self.texts = [
            [self.ax.text(x, y, "", ha="center", va="center") for x in range(SIDE)]
            for y in range(SIDE)
        ]

    def show(self, grid):
        self.image.set_data(np.ma.masked_invalid(grid))
        for text, mm in zip(np.ravel(self.texts), grid.ravel()):
            text.set_text("-" if np.isnan(mm) else f"{mm:.0f}")
            # Both ends of the color map are dark
            text.set_color("white" if abs(mm / self.max_mm - 0.5) > 0.35 else "black")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("-p", "--port", help="serial port (default: the first node found)")
    parser.add_argument("-m", "--max", type=int, default=2000, help="distance in mm shown as full blue (default: 2000)")
    args = parser.parse_args()

    with serial.Serial(args.port or find_node(), timeout=0.05) as ser:
        view = Map(args.max)
        plt.show(block=False)
        pending = b""  # incomplete last block
        last = 0.0
        while plt.fignum_exists(view.fig.number):
            pending += ser.read(ser.in_waiting or 1)
            # An empty line ends each measurement. Only the newest one is shown
            *blocks, pending = pending.split(b"\r\n\r\n")
            if blocks and (grid := parse(blocks[-1])) is not None:
                view.show(np.fliplr(grid))
                last = time.monotonic()
            view.ax.set_title("ToF sensor" if time.monotonic() - last < 1 else "ToF sensor: no data")
            view.fig.canvas.draw_idle()
            view.fig.canvas.flush_events()


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
    except serial.SerialException as error:
        raise SystemExit(f"connection lost: {error}")
