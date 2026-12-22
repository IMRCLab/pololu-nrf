# fw-xiao-nrf52840-node

## Flashing

The XIAO ships with a UF2 bootloader (plus SoftDevice S140), so no debugger is needed.
The app is linked to start at `0x27000`, right after the SoftDevice ([`memory.x`](memory.x)).

1. Double-tap the reset button: a USB drive named `XIAO-…` appears.
2. Build and copy:

```bash
cargo run --release
```

[`flash.sh`](flash.sh) (the cargo runner) converts the ELF into a UF2 file with
[`uf2.py`](uf2.py) and copies it to the drive. The board restarts into the blink
program by itself.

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

### OTA button (`--features ota-button`)

With a push button from **D0** (P0.02) to GND, build with `--features ota-button`:
pressing the button restarts into BLE OTA mode, and the reset button is a normal reset
again. Without a button wired, D0's pull-up keeps it inactive. Keep the feature in every
later build of that board, otherwise OTA goes back to the reset button.
