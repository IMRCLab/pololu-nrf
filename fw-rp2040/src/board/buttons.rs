//! Pushbuttons A, B and C of the Pololu 3pi+ 2040.
//!
//! None of the buttons has a pin of its own (see
//! pololu-3pi-2040-robot/c/pololu_3pi_2040_robot/button.c):
//!
//! | Button | Pin           | Shared with                    |
//! |--------|---------------|--------------------------------|
//! | A      | GP25          | Yellow LED ([`YellowLed`])     |
//! | B      | QSPI_SS       | Flash chip select (BOOTSEL)    |
//! | C      | GP0           | Display D/C ([`Display`])      |
//!
//! Each button pulls its pin low when pressed. To read it, the pin's output
//! driver is disabled for a moment (via the `OEOVER` field of the GPIO's
//! `CTRL` register), the pad is sampled, and the driver is enabled again. The
//! other driver keeps owning the pin and its configuration the whole time;
//! the yellow LED merely goes dark for a few µs.
//!
//! The pin sharing is reflected in the API:
//! - [`ButtonA`] needs no peripheral: [`YellowLed`] owns GP25.
//! - [`ButtonB`] owns the `BOOTSEL` peripheral. Reading it stalls flash
//!   access (and core 1) for a few tens of µs.
//! - [`ButtonC`] borrows the [`Display`] while reading. Holding `&Display`
//!   proves that no display transfer is in progress, which a floating D/C line
//!   would corrupt.
//!
//! [`YellowLed`]: super::yellow_led::YellowLed

use embassy_rp::Peri;
use embassy_rp::bootsel::is_bootsel_pressed;
use embassy_rp::pac;
use embassy_rp::peripherals::BOOTSEL;
use embassy_time::{Duration, Instant, block_for};

use super::display::Display;

/// A debounced change of a button's state, see [`Debouncer::update`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Pressed,
    Released,
}

/// Turns raw button readings into debounced press and release events.
///
/// Like `button_check()` in the official C library: a change of state is only
/// reported if the previous event is more than [`Debouncer::debounce`] ago.
/// Usable for anything that reads as a bool, e.g. the bump sensors.
pub struct Debouncer {
    /// Minimum time between two events (default: 10 ms).
    pub debounce: Duration,
    last_pressed: bool,
    last_event: Option<Instant>,
}

impl Default for Debouncer {
    fn default() -> Self {
        Self::new()
    }
}

impl Debouncer {
    pub const fn new() -> Self {
        Self {
            debounce: Duration::from_millis(10),
            last_pressed: false,
            last_event: None,
        }
    }

    /// Feeds a raw reading; returns an event if the debounced state changed.
    pub fn update(&mut self, pressed: bool) -> Option<Event> {
        let now = Instant::now();
        let settled = self
            .last_event
            .is_none_or(|t| now.saturating_duration_since(t) > self.debounce);
        if pressed == self.last_pressed || !settled {
            return None;
        }
        self.last_pressed = pressed;
        self.last_event = Some(now);
        Some(if pressed {
            Event::Pressed
        } else {
            Event::Released
        })
    }
}

/// Reads a bank 0 GPIO whose output driver belongs to someone else: disables
/// the output, waits for the level to settle, samples the pad, and restores
/// the output override. Returns `true` if the pin is low (button pressed).
fn read_shared_pin_low(pin: usize) -> bool {
    let ctrl = pac::IO_BANK0.gpio(pin).ctrl();
    critical_section::with(|_| {
        let original = ctrl.read().oeover();
        ctrl.modify(|w| w.set_oeover(pac::io::vals::Oeover::DISABLE));
        block_for(Duration::from_micros(2));
        let high = pac::SIO.gpio_in(0).read() & (1 << pin) != 0;
        ctrl.modify(|w| w.set_oeover(original));
        !high
    })
}

/// Button A on GP25, shared with the yellow LED (which pulls the pin up).
pub struct ButtonA {
    pub debouncer: Debouncer,
}

// Full driver API, like the official libraries; not every method is used yet
#[allow(dead_code)]
impl ButtonA {
    const PIN: usize = 25;

    pub const fn new() -> Self {
        Self {
            debouncer: Debouncer::new(),
        }
    }

    pub fn is_pressed(&mut self) -> bool {
        read_shared_pin_low(Self::PIN)
    }

    /// Debounced press/release event, if any.
    pub fn check(&mut self) -> Option<Event> {
        let pressed = self.is_pressed();
        self.debouncer.update(pressed)
    }
}

/// Button B on the flash chip select (QSPI_SS), which is also BOOTSEL.
pub struct ButtonB {
    bootsel: Peri<'static, BOOTSEL>,
    pub debouncer: Debouncer,
}

#[allow(dead_code)]
impl ButtonB {
    pub fn new(bootsel: Peri<'static, BOOTSEL>) -> Self {
        Self {
            bootsel,
            debouncer: Debouncer::new(),
        }
    }

    /// Must be called from core 0. Pauses core 1 and waits for flash DMA
    /// transfers while reading.
    pub fn is_pressed(&mut self) -> bool {
        is_bootsel_pressed(self.bootsel.reborrow())
    }

    /// Debounced press/release event, if any.
    pub fn check(&mut self) -> Option<Event> {
        let pressed = self.is_pressed();
        self.debouncer.update(pressed)
    }
}

/// Button C on GP0, shared with the display's D/C line.
pub struct ButtonC {
    pub debouncer: Debouncer,
}

#[allow(dead_code)]
impl ButtonC {
    const PIN: usize = 0;

    /// Enables the pull-up on GP0 (needed to read the button; it does not
    /// matter while the display drives the pin).
    pub fn new(_display: &Display) -> Self {
        pac::PADS_BANK0.gpio(Self::PIN).modify(|w| {
            w.set_pue(true);
            w.set_pde(false);
        });
        Self {
            debouncer: Debouncer::new(),
        }
    }

    /// Borrowing the display guarantees that no transfer is in progress.
    pub fn is_pressed(&mut self, _display: &Display) -> bool {
        read_shared_pin_low(Self::PIN)
    }

    /// Debounced press/release event, if any.
    pub fn check(&mut self, display: &Display) -> Option<Event> {
        let pressed = self.is_pressed(display);
        self.debouncer.update(pressed)
    }
}

/// All three buttons, for convenience.
pub struct Buttons {
    pub a: ButtonA,
    pub b: ButtonB,
    pub c: ButtonC,
}

impl Buttons {
    pub fn new(bootsel: Peri<'static, BOOTSEL>, display: &Display) -> Self {
        Self {
            a: ButtonA::new(),
            b: ButtonB::new(bootsel),
            c: ButtonC::new(display),
        }
    }
}
