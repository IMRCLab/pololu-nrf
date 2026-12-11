# Supported features

Compared with Pololu's official [C library and MicroPython library](https://github.com/pololu/pololu-3pi-2040-robot):

| Feature | Hardware | Official C | Official MicroPython | This firmware |
|---|---|:-:|:-:|---|
| Yellow LED | GP25, active low | ✅ | ✅ | ✅ [`board/yellow_led.rs`](src/board/yellow_led.rs) |
| Display | 128×64 SH1106 OLED (SPI0) | ✅ | ✅ | ✅ [`board/display.rs`](src/board/display.rs) (`embedded-graphics`) |
| Motors | DRV8838 drivers, PWM + direction | ✅ | ✅ | ✅ [`board/motor.rs`](src/board/motor.rs) |
| Encoders | Quadrature, read by PIO | ❌ | ✅ | ✅ [`board/encoder.rs`](src/board/encoder.rs) |
| Battery voltage | ADC on GP26 (1/11 divider) | ✅ | ✅ | ✅ [`board/battery.rs`](src/board/battery.rs) |
| Buttons A, B, C | 3 pushbuttons on shared pins (see below) | ✅ | ✅ | ✅ [`board/buttons.rs`](src/board/buttons.rs) |
| RGB LEDs | 6× APA102-compatible (SPI0, shares data with the display) | ✅ | ✅ | ✅ [`board/rgb_leds.rs`](src/board/rgb_leds.rs) |
| Buzzer | PWM on GP7 (slice 3, channel B) | ❌ | ✅ | ✅ [`board/buzzer.rs`](src/board/buzzer.rs) |
| Line sensors | 5 IR reflectance sensors, read by PIO | ✅ | ✅ | ✅ [`board/ir_sensors.rs`](src/board/ir_sensors.rs) |
| Bump sensors | 2 IR sensors, read by PIO | ✅ | ✅ | ✅ [`board/ir_sensors.rs`](src/board/ir_sensors.rs) |
| IMU | LSM6DSO (accelerometer, gyro), LIS3MDL (magnetometer) | ❌ | ✅ | ❌ |
| Robot editions | Standard / Turtle / Hyper gear ratios | ❌ | ✅ | ❌ |
| USB drive | 14 MiB of the 16 MiB flash | ❌ | ✅ | ✅ [`storage/`](src/storage/) (see below) |

## Shared pins

Some pins serve two functions. The drivers handle this as follows:

| Pin | Functions | Handling |
|---|---|---|
| GP25 | Yellow LED (output) + Button A | `YellowLed` owns the pin. `ButtonA` disables the output for ~2 µs to sample the pin (the LED goes dark meanwhile). |
| QSPI_SS | Flash chip select + Button B (BOOTSEL) | `ButtonB` owns the `BOOTSEL` peripheral and uses `embassy_rp::bootsel`, which runs from RAM and pauses core 1 and flash DMA while reading. |
| GP0 | Display D/C (output) + Button C | `Display` owns the pin. `ButtonC` enables the pull-up and disables the output for ~2 µs to sample; reading requires `&Display`, so it cannot happen during a display transfer. |
| GP3 | Display data + RGB LED data (both SPI0 TX) | `Display` owns SPI0 with GP2 as its clock. The LEDs have their own clock pin (GP6), so each device ignores data sent to the other. `RgbLeds::show` requires `&mut Display`, parks GP2 low, routes the SPI0 clock to GP6 for the ~15 µs LED write, and switches back. |
| GP26 | Battery ADC + line sensor emitter control | `Battery` owns the pin. A line sensor reading drives it high (emitters on) from `start_read()` (or the start of `read()`) until `read()` returns, then restores the ADC configuration. Battery and IR sensors share one lock: `Battery::millivolts().await` waits while `read()` is measuring (~1.1 ms) and cancels a reading started by `start_read()`, which the next `read()` restarts. |

Like the MicroPython library, `RgbLeds` stores a color (`embedded-graphics` `Rgb888`, or HSV via `set_hsv`) and a global brightness (0–31) per LED; `show()` sends them. Index 0 is LED A.

As in the official libraries, buttons offer `is_pressed()` (raw state) and `check()` (debounced press/release event, `Debouncer::debounce` defaults to 10 ms).

## Line and bump sensors

`IrSensors::new` sets up PIO1 state machine 0 and splits into `line: LineSensors` and `bump: BumpSensors` (like `Buttons`). The API follows the MicroPython driver; methods that wait for the sensors are `async`:

| `LineSensors` | `BumpSensors` | Behavior |
|---|---|---|
| `read()` | `read()` | Raw readings (0–1024 µs, higher = less light reflected), index 0 is left. About 1.1 ms, or less if `start_read()` was called earlier |
| `start_read(emitters_on)` | `start_read(emitters_on)` | Start a reading in the background; `read()` finishes it |
| `read_calibrated()` | | 0–1000 between the calibrated extremes |
| `calibrate()` | `calibrate()` | Line: 10 readings, widen `cal_min`/`cal_max`; call repeatedly while sweeping over the line. Bump: 50 readings, set `threshold_min`/`threshold_max` to 140 %/160 % of the average; call once while not pressed |
| `reset_calibration()` | `reset_calibration()` | Back to uncalibrated (line: all 0, bump: never pressed) |
| | `left_is_pressed()`, `right_is_pressed()`, `left_changed()`, `right_changed()` | State after the latest `read()`, with hysteresis |
| | `left.check()`, `right.check()` | Debounced press/release events, like the buttons |

Line and bump sensors share the state machine and only one kind of reading runs at a time; each turns off the other's emitters. The PIO program is based on the C library's `qtr_sensor_counter.pio`, but charges the sensors itself (32 µs) so `start_read()` does not block.

The firmware calibrates the bump sensors at startup. The *IR sensors* demo shows the raw line sensor readings as bars and `L`/`R` while a bumper is pressed, and beeps on each bump.

# USB drive

Over USB, the robot shows up as a 14 MiB drive with `cfg.yml`, the configuration. If it is
missing, the robot creates it with the defaults and explanations. The power switch picks the mode
at boot (press reset to change it):

- **Robot mode**, battery power on (yellow LED blinks, fast on a storage error): the firmware reads
  `cfg.yml` and runs. A connected PC sees the drive without a medium.
- **USB mode**, battery power off, powered over USB (yellow LED on, display shows "USB Mode"): the
  PC reads and writes the drive. Eject it before unplugging.

The drive is the flash after the first 2 MiB, so it survives flashing this firmware. The robot
formats the drive itself, with a fixed layout, whenever it finds another one, e.g. on first use or
after formatting on the PC. This takes about 30 s (yellow LED on, display shows "Erasing Flash",
then "Formatting Flash") and keeps `cfg.yml`.

`cfg.yml` is a YAML subset: `key: value` per line, in at most two levels, and `#` comments.
Unknown keys and invalid values are ignored. For example:

```yaml
demo:               # demos
  sound: true       # startup jingle and a tone per button press
  spin_speed: 0.3   # spin left and right up to this motor speed (0 to 1)
  rgb_brightness: 4 # RGB LED brightness, 0 (off) to 31
```

## Buzzer

`Buzzer` follows the MicroPython driver and Pololu's C/C++ [buzzer library](https://github.com/pololu/pololu-buzzer-arduino), and understands the same music strings (e.g. `"!T240 L8 MS a gafaeada c+adaeafa"`; the syntax is documented in [`board/buzzer.rs`](src/board/buzzer.rs)). Volumes are 0–15 and map to the MicroPython duty-cycle table; frequencies are clamped to 40 Hz–10 kHz as in the C library.

| Method | Behavior |
|---|---|
| `play_frequency(hz, volume)`, `play_note(note, volume)`, `on()` | Start a tone that lasts until `off()` |
| `play_tone(hz, duration, volume).await`, `beep().await` | Play a tone for a given time |
| `play(music).await` | Play a music string and return when it is done |
| `play_in_background(music)` + `update()` | Start a music string without blocking; call `update()` about every millisecond (like the C library's `PLAY_CHECK` mode). It returns each `Note` as it starts, taking the place of the MicroPython callback. `is_playing()` and `off()` work as in MicroPython. |

`Melody` parses a music string into `Note`s (note number, duration, volume and beat position, matching the `notes`, `durations`, `volumes` and `beats` lists of the MicroPython driver) one at a time, without allocating.

The firmware plays a startup jingle, and the demo menu plays a short tone for each button press (both off with `sound: false` in `cfg.yml`).

# Demos

In robot mode, the display shows a menu of demos, like the program menu of the MicroPython firmware: **A** moves the selection up, **C** moves it down, and **B** runs the selected demo. A demo returns to the menu when it is done, or right away when **B** is pressed again. The menu then stops the motors, silences the buzzer and turns off the RGB LEDs.

| Demo | What it does |
|---|---|
| Spin slow | After a 1 s delay, turns in place at 20 % motor power for 15 s (ramping up and winding down over 0.5 s), showing the remaining time and the encoder counts |
| Spin fast | The same at 60 % motor power |
| IR sensors | Shows the raw line sensor readings as bars and `L`/`R` while a bumper is pressed, and beeps on each bump |

Demos live in [`src/demos/`](src/demos/). Each is an `async fn(&mut Robot)`; [`Robot`](src/robot.rs) holds all peripherals, and `Robot::poll()` (call it about every millisecond) advances background music and returns button presses. To add a demo, write the function and add a line to the `demos!` list in [`demos/mod.rs`](src/demos/mod.rs). Text helpers for the display are in [`ui.rs`](src/ui.rs), the menu in [`menu.rs`](src/menu.rs).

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
