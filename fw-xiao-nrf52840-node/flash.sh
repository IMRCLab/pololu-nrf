#!/usr/bin/env bash
# Cargo runner: ELF -> UF2, then copy it to the XIAO's bootloader drive.
# Enter the bootloader first: double-tap the reset button (a USB drive appears).
set -e
elf="$1"                      # cargo passes the built ELF path
rust-objcopy -O binary "$elf" "$elf.bin"
python3 "$(dirname "$0")/uf2.py" "$elf.bin" "$elf.uf2" 0x27000

drive=$(ls -d /run/media/"$USER"/XIAO* /media/"$USER"/XIAO* 2>/dev/null | head -1)
if [ -z "$drive" ]; then
  echo "No XIAO drive found: double-tap reset, then run again. UF2: $elf.uf2" >&2
  exit 1
fi
cp "$elf.uf2" "$drive/" && sync
echo "Flashed $drive"
