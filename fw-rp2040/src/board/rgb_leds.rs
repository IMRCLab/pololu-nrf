//! Six APA102-compatible RGB LEDs of the Pololu 3pi+ 2040.
//!
//! Wiring (see pololu-3pi-2040-robot/c/pololu_3pi_2040_robot/rgb_leds.c):
//!   GP3 = data (SPI0 TX, shared with the display), GP6 = clock (SPI0 SCK).
//!
//! The LEDs and the [`Display`] share SPI0 and its data line. Only the clock
//! lines are separate (GP2 for the display, GP6 for the LEDs), so whichever
//! device is not being written to sees no clock and ignores the data. The
//! [`Display`] owns SPI0 with GP2 as its clock; [`RgbLeds::show`] borrows the
//! display (proving that no display transfer is in progress), parks GP2 low,
//! routes the SPI0 clock to GP6, writes the LED frame, and switches back.
//! SPI0 already runs in mode 0 at 20 MHz for the display, which also suits
//! the LEDs (the official libraries use the same settings for both).
//!
//! Like the MicroPython library, [`RgbLeds`] keeps a color and a brightness
//! for each LED; [`RgbLeds::show`] sends them to the LEDs. Index 0 is LED A,
//! index 5 is LED F.
//!
//! Colors are `embedded-graphics` [`Rgb888`] values, so the named colors of
//! [`RgbColor`](embedded_graphics::pixelcolor::RgbColor) (e.g. `Rgb888::RED`)
//! can be used.

use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::pac;
use embassy_rp::peripherals::PIN_6;
use embedded_graphics::pixelcolor::{Rgb888, RgbColor};

use super::display::Display;

/// Number of RGB LEDs on the robot.
pub const LED_COUNT: usize = 6;

/// Maximum global brightness of an LED (5 bits).
pub const MAX_BRIGHTNESS: u8 = 31;

const DISPLAY_CLOCK_PIN: usize = 2;
const LED_CLOCK_PIN: usize = 6;
const FUNCSEL_SPI: u8 = 1;
const FUNCSEL_SIO: u8 = 5;

/// Start frame + one frame per LED + end frame. The end frame needs at least
/// `LED_COUNT / 2` more clock edges (`(n + 14) / 16` bytes, as in the
/// official libraries) to push the data through the chain.
const FRAME_LEN: usize = 4 + 4 * LED_COUNT + (LED_COUNT + 14) / 16;

pub struct RgbLeds {
    // Drives GP6 low while the LEDs are not written to
    _clk: Output<'static>,
    colors: [Rgb888; LED_COUNT],
    brightness: [u8; LED_COUNT],
}

// Full driver API, like the official libraries; not every method is used yet
#[allow(dead_code)]
impl RgbLeds {
    /// Takes GP6 and turns all LEDs off. Brightness starts at the maximum.
    pub fn new(clk: Peri<'static, PIN_6>, display: &mut Display) -> Self {
        let mut leds = Self {
            _clk: Output::new(clk, Level::Low),
            colors: [Rgb888::BLACK; LED_COUNT],
            brightness: [MAX_BRIGHTNESS; LED_COUNT],
        };
        leds.show(display);
        leds
    }

    /// Sets the color of one LED (call [`Self::show`] to update the LEDs).
    ///
    /// Panics if `led >= LED_COUNT`.
    pub fn set(&mut self, led: usize, color: Rgb888) {
        self.colors[led] = color;
    }

    /// Sets all LEDs to the same color.
    pub fn set_all(&mut self, color: Rgb888) {
        self.colors = [color; LED_COUNT];
    }

    /// The color of one LED, as last set.
    pub fn get(&self, led: usize) -> Rgb888 {
        self.colors[led]
    }

    /// Sets the color of one LED from hue (degrees, wraps at 360),
    /// saturation and value (0–255). See [`hsv_to_rgb`].
    pub fn set_hsv(&mut self, led: usize, h: u16, s: u8, v: u8) {
        self.set(led, hsv_to_rgb(h, s, v));
    }

    /// Sets the global brightness (0–31, larger values saturate) of one LED.
    ///
    /// The brightness scales the LED's current in 32 steps, independently of
    /// its color.
    pub fn set_brightness(&mut self, led: usize, brightness: u8) {
        self.brightness[led] = brightness.min(MAX_BRIGHTNESS);
    }

    /// Sets the global brightness (0–31) of all LEDs.
    pub fn set_brightness_all(&mut self, brightness: u8) {
        self.brightness = [brightness.min(MAX_BRIGHTNESS); LED_COUNT];
    }

    /// The global brightness of one LED.
    pub fn brightness(&self, led: usize) -> u8 {
        self.brightness[led]
    }

    /// Sets all LEDs to black and updates them.
    pub fn off(&mut self, display: &mut Display) {
        self.set_all(Rgb888::BLACK);
        self.show(display);
    }

    /// Sends the colors and brightness values to the LEDs.
    ///
    /// Borrowing the display guarantees that no display transfer is in
    /// progress. Blocks for roughly 15 µs (29 bytes at 20 MHz).
    pub fn show(&mut self, _display: &mut Display) {
        let mut frame = [0u8; FRAME_LEN];
        for (i, (color, brightness)) in self.colors.iter().zip(self.brightness).enumerate() {
            frame[4 + 4 * i..8 + 4 * i].copy_from_slice(&[
                0xE0 | brightness,
                color.b(),
                color.g(),
                color.r(),
            ]);
        }

        let spi = pac::SPI0;
        let sio = pac::SIO;
        let display_clock = pac::IO_BANK0.gpio(DISPLAY_CLOCK_PIN).ctrl();
        let led_clock = pac::IO_BANK0.gpio(LED_CLOCK_PIN).ctrl();

        critical_section::with(|_| {
            while spi.sr().read().bsy() {}

            // Park the display clock low (SCK idles low in SPI mode 0, so this
            // makes no edge), then route the SPI clock to the LEDs.
            sio.gpio_out(0)
                .value_clr()
                .write_value(1 << DISPLAY_CLOCK_PIN);
            sio.gpio_oe(0)
                .value_set()
                .write_value(1 << DISPLAY_CLOCK_PIN);
            display_clock.modify(|w| w.set_funcsel(FUNCSEL_SIO));
            led_clock.modify(|w| w.set_funcsel(FUNCSEL_SPI));

            for &byte in &frame {
                while !spi.sr().read().tnf() {}
                spi.dr().write(|w| w.set_data(byte as u16));
            }
            while spi.sr().read().bsy() {}

            // Give the clock back to the display; GP6 is driven low again by
            // `_clk`.
            led_clock.modify(|w| w.set_funcsel(FUNCSEL_SIO));
            display_clock.modify(|w| w.set_funcsel(FUNCSEL_SPI));

            // Drop what was shifted in meanwhile, like the embassy SPI driver
            // does after a write.
            while spi.sr().read().rne() {
                let _ = spi.dr().read();
            }
            spi.icr().write(|w| w.set_roric(true));
        });
    }
}

/// Converts hue (degrees, wraps at 360), saturation and value (both 0–255) to
/// RGB, in integer arithmetic like `RGBLEDs.hsv2rgb` of the MicroPython
/// library.
pub fn hsv_to_rgb(h: u16, s: u8, v: u8) -> Rgb888 {
    const H_SCALE: u32 = 360;
    const SIXTH: u32 = (H_SCALE + 3) / 6;
    if s == 0 {
        return Rgb888::new(v, v, v);
    }
    let (s32, v32) = (s as u32, v as u32);
    let h = h as u32 % H_SCALE;
    let region = h / SIXTH;
    let remainder = (h - region * SIXTH) * 6;
    // All results are <= v, so the casts do not truncate
    let p = (v32 * (255 - s32) / 255) as u8;
    let q = (v32 * (255 - s32 * remainder / H_SCALE) / 255) as u8;
    let t = (v32 * (255 - s32 * (H_SCALE - remainder) / H_SCALE) / 255) as u8;
    match region {
        0 => Rgb888::new(v, t, p),
        1 => Rgb888::new(q, v, p),
        2 => Rgb888::new(p, v, t),
        3 => Rgb888::new(p, q, v),
        4 => Rgb888::new(t, p, v),
        _ => Rgb888::new(v, p, q),
    }
}
