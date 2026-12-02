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
