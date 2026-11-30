# Supported features

Compared with Pololu's official [C library and MicroPython library](https://github.com/pololu/pololu-3pi-2040-robot):

| Feature | Hardware | Official C | Official MicroPython | This firmware |
|---|---|:-:|:-:|---|
| Yellow LED | GP25, active low | ✅ | ✅ | ✅ [`board/yellow_led.rs`](src/board/yellow_led.rs) |
| Display | 128×64 SH1106 OLED (SPI0) | ✅ | ✅ | ✅ [`board/display.rs`](src/board/display.rs) (`embedded-graphics`) |
| Motors | DRV8838 drivers, PWM + direction | ✅ | ✅ | ✅ [`board/motor.rs`](src/board/motor.rs) |
| Encoders | Quadrature, read by PIO | ❌ | ✅ | ✅ [`board/encoder.rs`](src/board/encoder.rs) |
| Battery voltage | ADC on GP26 (1/11 divider) | ✅ | ✅ | ✅ [`board/battery.rs`](src/board/battery.rs) |
| Buttons A, B, C | 3 pushbuttons | ✅ | ✅ | ❌ |
| RGB LEDs | 6× APA102-compatible | ✅ | ✅ | ❌ |
| Buzzer | PWM | ❌ | ✅ | ❌ |
| Line sensors | 5 IR reflectance sensors | ✅ | ✅ | ❌ |
| Bump sensors | 2 IR sensors | ✅ | ✅ | ❌ |
| IMU | LSM6DSO (accelerometer, gyro), LIS3MDL (magnetometer) | ❌ | ✅ | ❌ |
| Robot editions | Standard / Turtle / Hyper gear ratios | ❌ | ✅ | ❌ |

# Building and flashing

Pick a runner in `.cargo/config.toml`, then run `cargo run --release`.

## Debug probe (with defmt logs)

1. Set `runner = "probe-rs run --chip RP2040 --protocol swd"`.
2. Connect the probe to the 3pi+ (pin names on the underside of the PCB; you may need to solder pins):
   - Yellow → SWDIO
   - Orange → SWCLK
   - Black → GND
3. Power the robot and run `cargo run --release`. Logs appear in the terminal.

## USB bootloader (no logs)

1. Set `runner = "elf2uf2-rs -d"`.
2. Connect the robot via USB.
3. Hold **B**, press **Reset**, release **B**.
4. Run `cargo run --release`.

# USB drive (work in progress)

When connected over USB, the robot shows up as a USB drive (`0x1209:0x0001`,
"3pi+ 2040 drive"). The drive is the 14 MiB of flash after the firmware (from 2 MiB on, see
`memory.x`), so its files survive resets and firmware updates. On first boot, if the drive has
no boot sector or partition table yet, the firmware formats it as FAT with a `README.TXT`.
Flashing MicroPython (or anything else larger than 2 MiB) overwrites the drive.

Writes are cached per 4 KiB flash sector and reach flash 200 ms after the host stops writing,
or on eject. Eject the drive before unplugging.

The robot runs in one of two modes, chosen at boot from the power switch (changing it takes a
reset):

- **Robot mode** (yellow LED blinking): battery power is on. The firmware owns the drive
  (configuration, logs). If a cable is plugged in, the host sees the drive without a medium.
- **Drive mode** (yellow LED on): battery power is off, so the robot runs from USB. The host owns
  the drive; the robot does nothing else.

To use the drive: switch battery power off (or remove the batteries), connect USB and press
reset if the robot was already running. The firmware tells the two apart by the battery voltage
after the power switch (GP26): about 5.3 V when on, below 1 V when off.

## Configuration and logs

In robot mode, the firmware reads `config.txt` from the drive at boot (it creates the file with
the defaults and explanations if it is missing). Edit it in drive mode; changes apply at the next
start in robot mode. Unknown keys and invalid values are ignored.

Each start in robot mode writes a new log file `LOG001.BIN`, `LOG002.BIN`, ... (one above the
highest existing number; delete old ones from the PC). For now it records the battery voltage.
The file is written to flash every `log_flush_ms`, so switching off loses at most that much.
The yellow LED blinks fast if the drive or the log file can't be used.

Print logs as CSV (copy them from the drive first, or read them on the drive):

```bash
python3 tools/read_log.py "/run/media/$USER/3PI DRIVE/LOG001.BIN" > log001.csv
```

The mass storage class is a trimmed and patched copy of `deluge-usb-classes` in
`vendor/deluge-usb-classes` (see `PATCHES.md` there).

Test on Linux (replace `sdX`; `lsblk` lists the devices):

```bash
head -c 3000000 /dev/urandom > test.bin && cp test.bin "/run/media/$USER/3PI DRIVE/" && sync
```

Eject the drive, reset the robot with the cable still plugged in and battery power off, then:

```bash
cmp test.bin "/run/media/$USER/3PI DRIVE/test.bin" && echo same
```

To format from the host, unmount without ejecting and close anything that has the drive open:

```bash
sudo umount /dev/sdX && sudo mkfs.fat -n TEST /dev/sdX
```

On Windows and macOS, check that the drive mounts, that formatting it works, that ejecting it
works, and that a copied file is still the same after resetting the robot.
