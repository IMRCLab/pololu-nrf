//! Battery voltage after the power switch (VSW)
//!
//! GP26 measures VSW through a 1/11 divider. The pin is shared with the line
//! sensor emitter control: a reading waits for a line sensor reading in
//! progress and cancels one started in the background, see
//! [`ir_sensors::lock_battery_pin`].

use embassy_rp::Peri;
use embassy_rp::adc::{self, Adc};
use embassy_rp::gpio::Pull;
use embassy_rp::peripherals::{ADC, PIN_26};

use super::ir_sensors;

/// Above this, battery power is on. Measured on the 3pi+ 2040: about 5.3 V with
/// four AAA batteries switched on, below 0.9 V when switched off or without
/// batteries (only USB power).
const POWER_ON_MILLIVOLTS: u32 = 2500;

pub struct Battery {
    adc: Adc<'static, adc::Blocking>,
    channel: adc::Channel<'static>,
}

impl Battery {
    pub fn new(adc: Peri<'static, ADC>, pin: Peri<'static, PIN_26>) -> Self {
        Self {
            adc: Adc::new_blocking(adc, adc::Config::default()),
            channel: adc::Channel::new_pin(pin, Pull::None),
        }
    }

    /// Battery voltage after the power switch in mV, averaged over a few
    /// samples. Waits up to about 1.1 ms for a line sensor reading.
    pub async fn millivolts(&mut self) -> u32 {
        const SAMPLES: u32 = 16;
        // Keeps the line sensor emitters off GP26 while sampling
        let _gp26 = ir_sensors::lock_battery_pin().await;
        let sum: u32 = (0..SAMPLES)
            .map(|_| u32::from(self.adc.blocking_read(&mut self.channel).unwrap_or(0)))
            .sum();
        // 12-bit ADC, 3.3 V reference, 1/11 divider
        sum / SAMPLES * 3300 * 11 / 4096
    }

    /// Battery power is switched on (the board may also have USB power)
    pub async fn power_on(&mut self) -> bool {
        self.millivolts().await > POWER_ON_MILLIVOLTS
    }
}
