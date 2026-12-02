//! Yellow user LED of the Pololu 3pi+ 2040 on GP25 (active low).

use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::PIN_25;

pub struct YellowLed {
    pin: Output<'static>,
}

// Full driver API, like the official libraries; not every method is used yet
#[allow(dead_code)]
impl YellowLed {
    /// Takes GP25; the LED starts off.
    pub fn new(pin: Peri<'static, PIN_25>) -> Self {
        Self {
            pin: Output::new(pin, Level::High),
        }
    }

    pub fn on(&mut self) {
        self.pin.set_low();
    }

    pub fn off(&mut self) {
        self.pin.set_high();
    }

    /// Turns the LED on (`true`) or off (`false`).
    pub fn set(&mut self, on: bool) {
        self.pin
            .set_level(if on { Level::Low } else { Level::High });
    }

    pub fn toggle(&mut self) {
        self.pin.toggle();
    }

    pub fn is_on(&self) -> bool {
        self.pin.is_set_low()
    }
}
