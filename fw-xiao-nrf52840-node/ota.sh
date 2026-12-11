#!/usr/bin/env bash
# Cargo runner for flashing over BLE: ELF -> DFU package, then send it with ble_dfu.py.
# Enter OTA mode first: press the reset button once. Use it with
#   cargo run --release --config 'target.thumbv7em-none-eabihf.runner="./ota.sh"'
set -e
elf="$1"                      # cargo passes the built ELF path
dfu="$(realpath "$(dirname "$0")/../tools/ble-dfu")"  # absolute: the venv warns about ".." paths
rust-objcopy -O ihex "$elf" "$elf.hex"
"$dfu/.venv/bin/adafruit-nrfutil" dfu genpkg --dev-type 0x0052 --application "$elf.hex" "$elf.zip"
"$dfu/.venv/bin/python" "$dfu/ble_dfu.py" "$elf.zip"
