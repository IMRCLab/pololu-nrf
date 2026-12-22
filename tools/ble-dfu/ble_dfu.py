#!/usr/bin/env python3
"""Flashes an application over BLE to a Nordic bootloader in legacy DFU mode,
e.g. the XIAO nRF52840's bootloader advertising as "AdaDFU". Flashes every such board
it finds, one after another.

Package the firmware first:
  adafruit-nrfutil dfu genpkg --dev-type 0x0052 --application app.hex app.zip

Protocol (Nordic SDK 11 legacy DFU): commands go to the control point, the bootloader
answers there with notifications [0x10, command, status]. Size, init packet and image
go to the packet characteristic.
"""

import argparse
import asyncio
import json
import struct
import zipfile

from bleak import BleakClient, BleakScanner


def dfu_uuid(n):
    return f"0000{n:04x}-1212-efde-1523-785feabcd123"


CONTROL = dfu_uuid(0x1531)  # write: commands, notify: responses
PACKET = dfu_uuid(0x1532)  # write without response: data

# Commands
START, INIT, RECEIVE, VALIDATE, ACTIVATE, PRN_REQUEST = 1, 2, 3, 4, 5, 8
# Notifications: response to a command, packet receipt (bytes received so far)
RESPONSE, RECEIPT = 0x10, 0x11
SUCCESS = 1
APPLICATION = 0x04  # image type for START

CHUNK = 20  # bytes per write: fits the default BLE packet
RECEIPT_EVERY = 10  # chunks between receipts: our flow control
SCAN_S = 5  # how long to look for boards


def load(path):
    """(image, init packet) from an adafruit-nrfutil package."""
    with zipfile.ZipFile(path) as z:
        app = json.loads(z.read("manifest.json"))["manifest"]["application"]
        return z.read(app["bin_file"]), z.read(app["dat_file"])


async def flash(device, image, init):
    notifications = asyncio.Queue()

    async with BleakClient(device) as client:
        await client.start_notify(CONTROL, lambda _, data: notifications.put_nowait(bytes(data)))

        async def command(*data):
            await client.write_gatt_char(CONTROL, bytes(data), response=True)

        async def send(data):
            for i in range(0, len(data), CHUNK):
                await client.write_gatt_char(PACKET, data[i:i + CHUNK], response=False)

        async def wait(kind, timeout):
            while True:
                try:
                    data = await asyncio.wait_for(notifications.get(), timeout)
                except TimeoutError:
                    raise RuntimeError(f"no reply from the bootloader within {timeout} s") from None
                if data[0] == kind:
                    return data
                if data[0] == RESPONSE:  # an answer while waiting for a receipt: it stopped
                    raise RuntimeError(f"bootloader stopped: {data.hex(' ')}")

        async def expect(cmd, timeout=30):
            data = await wait(RESPONSE, timeout)
            if data[1:3] != bytes([cmd, SUCCESS]):
                raise RuntimeError(f"command {cmd} failed: {data.hex(' ')}")

        print("start (erasing flash)")
        await command(START, APPLICATION)
        await send(struct.pack("<III", 0, 0, len(image)))  # SoftDevice, bootloader, app size
        await expect(START)

        print("init packet")
        await command(INIT, 0)
        await send(init)
        await command(INIT, 1)
        await expect(INIT)

        await command(PRN_REQUEST, *struct.pack("<H", RECEIPT_EVERY))
        await command(RECEIVE)
        for n, offset in enumerate(range(0, len(image), CHUNK), 1):
            await send(image[offset:offset + CHUNK])
            # After the last chunk the bootloader answers RECEIVE instead (expected below)
            if n % RECEIPT_EVERY == 0 and offset + CHUNK < len(image):
                received = struct.unpack("<I", (await wait(RECEIPT, 10))[1:5])[0]
                print(f"\r{received}/{len(image)} bytes", end="", flush=True)
                # Writes without response can get lost on the way
                if received != n * CHUNK:
                    raise RuntimeError(f"bootloader got {received} bytes, sent {n * CHUNK}")
        await expect(RECEIVE)
        print(f"\r{len(image)}/{len(image)} bytes")

        await command(VALIDATE)
        await expect(VALIDATE)

        print("activate and restart")
        try:
            await command(ACTIVATE)
        except Exception:
            pass  # the bootloader restarts right away, so the link may drop before the reply


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("package", help="zip from adafruit-nrfutil dfu genpkg")
    parser.add_argument("-a", "--address", nargs="+", help="device addresses (default: every device named --name)")
    parser.add_argument("-n", "--name", default="AdaDFU", help="advertised name to look for")
    args = parser.parse_args()

    image, init = load(args.package)
    print(f"{args.package}: {len(image)} bytes, init packet {len(init)} bytes")

    devices = args.address
    if devices is None:
        print(f"scanning for {args.name} ...")
        found = await BleakScanner.discover(timeout=SCAN_S)
        devices = sorted(d.address for d in found if d.name == args.name)
        if not devices:
            raise SystemExit(f"no {args.name} found: press reset once to enter OTA mode")
        print(f"found {len(devices)}: {' '.join(devices)}")

    failed = []
    for address in devices:
        print(f"--- {address}")
        try:
            await flash(address, image, init)
        except Exception as e:
            print(f"\nfailed: {e}")
            failed.append(address)

    print(f"done: {len(devices) - len(failed)}/{len(devices)} flashed")
    if failed:
        raise SystemExit(f"failed: {' '.join(failed)} (still in OTA mode: run again with -a)")


if __name__ == "__main__":
    asyncio.run(main())
