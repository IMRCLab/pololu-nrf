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

2. Build and make a DFU package:

```bash
cargo build --release
rust-objcopy -O ihex target/thumbv7em-none-eabihf/release/fw-xiao-blink blink.hex
../tools/ble-dfu/.venv/bin/adafruit-nrfutil dfu genpkg --dev-type 0x0052 --application blink.hex blink.zip
```

3. Press reset once: the bootloader advertises as `AdaDFU`.
4. Flash over the PC's Bluetooth; the board restarts with the new firmware:

```bash
../tools/ble-dfu/.venv/bin/python ../tools/ble-dfu/ble_dfu.py blink.zip
```

The new firmware must keep `ota_on_reset_button`, otherwise only UF2 works afterwards.
To restart without entering OTA mode, unplug the power.
External button will be added later for triggering OTA mode to recover the reset button functionality.