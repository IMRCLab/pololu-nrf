# fw-xiao-nrf52840-node

Reads a VL53L8CX time-of-flight sensor (8x8 distances, 15 Hz) and prints them over USB.

## ToF sensor

Wiring for the [Pololu carrier](https://www.pololu.com/product/3419); leave the other pins
open. Keep the wires short (under 8 cm).

| Carrier | XIAO |
|---|---|
| VIN | 3V3 (not 5V: the signals have the same voltage as VIN) |
| GND | GND |
| CS | D1 |
| SCL/MCLK | D8 |
| MISO | D9 |
| SDA/MOSI | D10 |

The sensor has no flash, so its firmware (86 KB, part of the
[`vl53-8x8`](https://crates.io/crates/vl53-8x8) crate) is uploaded at every start.

| LED | Meaning |
|---|---|
| green | measuring |
| blue | measuring, something is closer than 20 cm |
| red, blinking | no sensor found |
| red + green, blinking | another sensor error |

To see the distances:

```bash
screen /dev/serial/by-id/usb-IMRCLab_XIAO_nRF52840_node-if00
```

Each block of 8 lines is one measurement in mm, `-` = no valid distance. The zones are in the
sensor's order: the lens flips the image, so the first value is the top right of the scene.

## Flashing

The XIAO ships with a UF2 bootloader (plus SoftDevice S140), so no debugger is needed.
The app is linked to start at `0x27000`, right after the SoftDevice ([`memory.x`](memory.x)).

1. Double-tap the reset button: a USB drive named `XIAO-…` appears.
2. Build and copy:

```bash
cargo run --release
```

[`flash.sh`](flash.sh) (the cargo runner) converts the ELF into a UF2 file with
[`uf2.py`](uf2.py) and copies it to the drive. The board restarts into the new
firmware by itself.

## Over the air (BLE)

Pressing the reset button **once** makes the firmware restart into the bootloader's BLE
OTA mode (it checks the reset reason, see `ota_on_reset_button` in
[`src/main.rs`](src/main.rs)). A double tap still opens the UF2 drive.

1. Once: flash this firmware over UF2 (above), and set up the PC tools
   ([`tools/ble-dfu`](../tools/ble-dfu/ble_dfu.py)):

```bash
cd ../tools/ble-dfu && python3 -m venv .venv && .venv/bin/pip install bleak adafruit-nrfutil
```

2. Press reset once: the bootloader advertises as `AdaDFU`.
3. Build and flash over the PC's Bluetooth; the board restarts with the new firmware:

```bash
cargo run --release --config 'target.thumbv7em-none-eabihf.runner="./ota.sh"'
```
or choose the runner in .cargo/config.toml

[`ota.sh`](ota.sh) packages the ELF with `adafruit-nrfutil` and sends it with `ble_dfu.py`,
to every board in OTA mode, one after another.

The new firmware must keep `ota_on_reset_button`, otherwise only UF2 works afterwards.
To restart without entering OTA mode, unplug the power.
External button will be added later for triggering OTA mode to recover the reset button functionality.