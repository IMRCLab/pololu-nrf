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
| Buzzer | PWM | ❌ | ✅ | ❌ |
| Line sensors | 5 IR reflectance sensors | ✅ | ✅ | ❌ |
| Bump sensors | 2 IR sensors | ✅ | ✅ | ❌ |
| IMU | LSM6DSO (accelerometer, gyro), LIS3MDL (magnetometer) | ❌ | ✅ | ❌ |
| Robot editions | Standard / Turtle / Hyper gear ratios | ❌ | ✅ | ❌ |

## Shared pins

Some pins serve two functions. The drivers handle this as follows:

| Pin | Functions | Handling |
|---|---|---|
| GP25 | Yellow LED (output) + Button A | `YellowLed` owns the pin. `ButtonA` disables the output for ~2 µs to sample the pin (the LED goes dark meanwhile). |
| QSPI_SS | Flash chip select + Button B (BOOTSEL) | `ButtonB` owns the `BOOTSEL` peripheral and uses `embassy_rp::bootsel`, which runs from RAM and pauses core 1 and flash DMA while reading. |
| GP0 | Display D/C (output) + Button C | `Display` owns the pin. `ButtonC` enables the pull-up and disables the output for ~2 µs to sample; reading requires `&Display`, so it cannot happen during a display transfer. |
| GP3 | Display data + RGB LED data (both SPI0 TX) | `Display` owns SPI0 with GP2 as its clock. The LEDs have their own clock pin (GP6), so each device ignores data sent to the other. `RgbLeds::show` requires `&mut Display`, parks GP2 low, routes the SPI0 clock to GP6 for the ~15 µs LED write, and switches back. |
| GP26 | Battery ADC + line sensor emitter control | `Battery` owns the pin. Not yet shared: once line sensors are supported, read the battery only when no line sensor reading is in progress. |

Like the MicroPython library, `RgbLeds` stores a color (`embedded-graphics` `Rgb888`, or HSV via `set_hsv`) and a global brightness (0–31) per LED; `show()` sends them. Index 0 is LED A.

As in the official libraries, buttons offer `is_pressed()` (raw state) and `check()` (debounced press/release event, `Debouncer::debounce` defaults to 10 ms).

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
