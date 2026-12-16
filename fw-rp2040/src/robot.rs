//! All robot hardware in one place, handed to the menu and to each demo.

use embassy_time::{Duration, Instant};

use crate::board::{
    battery::Battery,
    buttons::{Buttons, Event},
    buzzer::Buzzer,
    display::Display,
    encoder::Encoders,
    ir_sensors::{BumpSensors, LineSensors},
    motor::MotorController,
    rgb_leds::RgbLeds,
};
use crate::storage::config::Config;

/// One of the three pushbuttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    A,
    B,
    C,
}

/// The robot's peripherals. Demos borrow it mutably while they run.
pub struct Robot {
    pub display: Display,
    pub buttons: Buttons,
    pub buzzer: Buzzer,
    pub motors: MotorController,
    pub encoders: Encoders,
    pub battery: Battery,
    pub rgb_leds: RgbLeds,
    pub line_sensors: LineSensors,
    /// Calibrated at startup
    pub bump_sensors: BumpSensors,
    /// Settings from `cfg.yml`
    pub config: Config,
    /// When [`Robot::poll`] last read the buttons.
    last_button_check: Instant,
}

impl Robot {
    /// How often [`Robot::poll`] reads the buttons. Reading button B stalls
    /// flash access for a few tens of µs, so not on every call.
    const BUTTON_PERIOD: Duration = Duration::from_millis(10);

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        display: Display,
        buttons: Buttons,
        buzzer: Buzzer,
        motors: MotorController,
        encoders: Encoders,
        battery: Battery,
        rgb_leds: RgbLeds,
        line_sensors: LineSensors,
        bump_sensors: BumpSensors,
        config: Config,
    ) -> Self {
        Self {
            display,
            buttons,
            buzzer,
            motors,
            encoders,
            battery,
            rgb_leds,
            line_sensors,
            bump_sensors,
            config,
            last_button_check: Instant::now(),
        }
    }

    /// Housekeeping for the main loop of the menu and of each demo; call it
    /// about every millisecond. Advances background music
    /// ([`Buzzer::update`]), reads the buttons every 10 ms, and returns the
    /// button that was just pressed (debounced), if any.
    ///
    /// Must not be called during a display transfer (button C shares the
    /// display's D/C pin), which holding `&mut self` guarantees.
    pub fn poll(&mut self) -> Option<Button> {
        self.buzzer.update();
        let now = Instant::now();
        if now.saturating_duration_since(self.last_button_check) < Self::BUTTON_PERIOD {
            return None;
        }
        self.last_button_check = now;
        // Read all three every time to keep each debouncer up to date
        let events = [
            (Button::A, self.buttons.a.check()),
            (Button::B, self.buttons.b.check()),
            (Button::C, self.buttons.c.check(&self.display)),
        ];
        events
            .into_iter()
            .find(|(_, event)| *event == Some(Event::Pressed))
            .map(|(button, _)| button)
    }

    /// Plays `music` in the background, unless sound is turned off in
    /// `cfg.yml` (`demo.sound`).
    pub fn play_sound(&mut self, music: &'static str) {
        if self.config.demo.sound {
            self.buzzer.play_in_background(music);
        }
    }

    /// Puts the actuators into a safe, quiet state: motors stopped, buzzer
    /// silent, RGB LEDs off. The menu calls this after each demo.
    pub fn stop_all(&mut self) {
        self.motors.stop();
        self.buzzer.off();
        self.rgb_leds.off(&mut self.display);
    }
}
