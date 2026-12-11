# fw-xiao-nrf52840-node

## Prerequisites

The runner scripts call `rust-objcopy`. That command needs both of these:

```bash
rustup component add llvm-tools
cargo install cargo-binutils
```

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
External button will be added later for triggering OTA mode to recover the reset button functionality.
## USB drive and log

The XIAO has a 2 MiB QSPI flash chip (Puya P25Q16H) next to the nRF52840. The firmware uses it
as a USB drive (`0x1209:0x0001`, "XIAO nRF52840 drive", label `XIAO LOG`) that holds one file:

- `LOG.BIN`: log of the last run in logging mode, 1920 KiB, read on the PC.

64 KiB are free for other small files. The UF2 and BLE OTA bootloaders don't use this flash, so
the drive survives firmware updates.

Only the firmware formats the drive, with a fixed layout (see
[`src/storage/layout.rs`](src/storage/layout.rs)): FAT12, one FAT, 4 KiB clusters, and
`LOG.BIN` at a fixed place in flash so the log can be written without the filesystem. Every boot
checks the layout. If it is different (formatted on a PC, `LOG.BIN` deleted or replaced), the
firmware formats the drive again (well under a second, the LED white). Everything else on the
drive is lost.

The board runs in one of two modes, chosen at boot (changing it takes a reset):

- **Drive mode** (LED blue): a PC set up the USB device within 2 s of boot. The PC owns the
  drive; the board does nothing else. Red blinking fast as well: the drive couldn't be
  formatted, the PC sees it without a filesystem.
- **Logging mode** (LED cycling red, green, blue): no PC (powered from a battery or the 5V pin,
  or a USB charger). The firmware owns the drive. A PC plugged in later sees the drive without a
  medium.

To read the log: plug the board into the PC and press reset (or unplug and plug in again).
Pressing reset once currently starts BLE OTA mode (see above), so unplugging is the reliable
way.

Writes from the PC are cached per 4 KiB flash sector and reach flash 200 ms after the PC stops
writing, or on eject. Eject the drive before unplugging.

### Log

Each start in logging mode overwrites `LOG.BIN`: copy it to the PC before running the board
again. The start erases what the previous run wrote (about 8 ms per 64 KiB), then the log is
written straight into erased flash, so nothing is erased while logging. Switching off loses at
most the last 500 ms (`LOG_FLUSH` in [`src/main.rs`](src/main.rs)). When `LOG.BIN` is full,
logging stops. The LED blinks red fast if the flash, the drive or the log can't be used.

For now the firmware logs one example event, `heartbeat` (a counter, every 100 ms). An entry of
it takes 9 bytes: 90 B/s, so `LOG.BIN` holds about 6 hours. At 2 KB/s it would hold about
16 minutes. Programming a 256-byte page takes about 2 ms (the QSPI transfer runs without the
CPU), so the flash takes up to about 100 KB/s.

The log describes itself: its header lists the event types with their variable names and types,
followed by the entries (event id, time in µs as a `u32` that wraps every 71.6 minutes, values).
Event types are declared in [`src/storage/logger.rs`](src/storage/logger.rs) with the `events!`
macro, which also generates the method that logs one entry (e.g. `logger.heartbeat(count)`); see
there for the exact format. It is the format of the 3pi+ 2040 log (`fw-rp2040`, branch `usb-msc`)
with the magic `XNRF`.

Print the log as CSV (one row per value: time, event, variable, value):

```bash
python3 tools/read_log.py "/run/media/$USER/XIAO LOG/LOG.BIN" > log.csv
```

The mass storage class is the patched copy in
[`../fw-rp2040/vendor/deluge-usb-classes`](../fw-rp2040/vendor/deluge-usb-classes).

Test on Linux:

```bash
head -c 50000 /dev/urandom > test.bin && cp test.bin "/run/media/$USER/XIAO LOG/" && sync
```

Eject the drive, unplug the board and plug it in again, then:

```bash
cmp test.bin "/run/media/$USER/XIAO LOG/test.bin" && echo same
```
