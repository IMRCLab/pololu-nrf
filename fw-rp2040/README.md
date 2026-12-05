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
`memory.x`), so its files survive resets and firmware updates. Flashing MicroPython (or anything
else larger than 2 MiB) overwrites the drive.

The drive holds two files:

- `CONFIG.TXT`: robot configuration, edited on the PC.
- `LOG.BIN`: log of the last run in robot mode, 13 MiB, read on the PC.

About 0.9 MiB are free for other small files.

Only the robot formats the drive, with a fixed layout (see `src/layout.rs`): FAT12, one FAT,
4 KiB clusters, and `LOG.BIN` at a fixed place in flash so the log can be written without the
filesystem. Every boot checks the layout. If it is different (formatted on a PC, `LOG.BIN`
deleted or replaced), the robot formats the drive again: about 30 s with the yellow LED on.
`CONFIG.TXT` is kept; everything else on the drive is lost.

Writes from the PC are cached per 4 KiB flash sector and reach flash 200 ms after the PC stops
writing, or on eject. Eject the drive before unplugging.

The robot runs in one of two modes, chosen at boot from the power switch (changing it takes a
reset):

- **Robot mode** (yellow LED blinking): battery power is on. The firmware owns the drive
  (configuration, log). If a cable is plugged in, the PC sees the drive without a medium.
- **Drive mode** (yellow LED on): battery power is off, so the robot runs from USB. The PC owns
  the drive; the robot does nothing else.

To use the drive: switch battery power off (or remove the batteries), connect USB and press
reset if the robot was already running. The firmware tells the two apart by the battery voltage
after the power switch (GP26): about 5.3 V when on, below 1 V when off.

## Configuration and log

In robot mode, the firmware reads `CONFIG.TXT` at boot (it creates the file with the defaults and
explanations if it is missing; at most 2 KiB are read). Edit it in drive mode; changes apply at
the next start in robot mode. Unknown keys and invalid values are ignored.

Each start in robot mode overwrites `LOG.BIN`: copy it to the PC before running the robot again.
It records the applied motor PWM (signed duty cycle) and both encoder counts every
`log_period_ms` (default 10 ms = 100 Hz), and the battery voltage once per second. A motor entry
takes 17 bytes: at 100 Hz about 1.7 KB/s, so `LOG.BIN` holds about 2.2 hours. The log is written straight into flash that was erased
beforehand, so logging never erases flash while the robot runs (about 0.5 ms per 256 bytes of
log). Instead, the start in robot mode erases what the previous run wrote: about 150 ms per
64 KiB. Switching off loses at most the last `log_flush_ms` of the log. When `LOG.BIN` is full,
logging stops. The yellow LED blinks fast if the drive or the log can't be used.

The log describes itself, like the Crazyflie's uSD deck event log: its header lists the event
types (`motors`, `battery`) with their variable names and types, followed by the entries (event
id, time in µs as a `u32` that wraps every 71.6 minutes and is unwrapped by the reader,
values). So the tools read any log, also after the firmware logs other events,
and the format version in the header marks future format changes. Event types are declared in
`src/logger.rs` with the `events!` macro, which also generates the method that logs one entry
(e.g. `logger.battery(millivolts)`); see there for the exact format.

Print the log as CSV (one row per value: time, event, variable, value; the PWM is in units of
1/10000 of full duty, the battery voltage in mV):

```bash
python3 tools/read_log.py "/run/media/$USER/3PI DRIVE/LOG.BIN" > log.csv
```

Plot it (needs `pip install matplotlib`): a histogram of the intervals between motor entries (how
well the log period is held, including rare long gaps), the battery voltage, and PWM and wheel angular velocity over time
for the left and right motor, to see how well the PWM matches the wheel speed. The velocity is
the encoder count change over a centered 50 ms window (`--window-ms`), converted with the counts
per wheel revolution of the robot's edition (`--edition standard|turtle|hyper`, default standard:
358.3 counts per revolution; or `--counts-per-rev`). At the bottom, angular velocity against PWM
for each wheel, split by increasing and decreasing PWM: shows the motor's dead band, the slope
and any hysteresis (the two directions forming separate branches). Without `-o`, the plot opens
in a window.

```bash
python3 tools/plot_log.py "/run/media/$USER/3PI DRIVE/LOG.BIN" -o log.png
```

The mass storage class is a trimmed and patched copy of `deluge-usb-classes` in
`vendor/deluge-usb-classes` (see `PATCHES.md` there). Flash erases use the boot ROM's 64 KiB
block erase (`src/flash_erase.rs`), about 4x faster than embassy-rp's 4 KiB sector erases.

Test on Linux:

```bash
head -c 500000 /dev/urandom > test.bin && cp test.bin "/run/media/$USER/3PI DRIVE/" && sync
```

Eject the drive, reset the robot with the cable still plugged in and battery power off, then:

```bash
cmp test.bin "/run/media/$USER/3PI DRIVE/test.bin" && echo same
```

On Windows and macOS, check that the drive mounts, that ejecting it works, and that a copied
file is still the same after resetting the robot.
