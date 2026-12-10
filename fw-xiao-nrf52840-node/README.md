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

