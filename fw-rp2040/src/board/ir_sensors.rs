//! Infrared line sensors (5, facing down) and bump sensors (2, behind the
//! front bumper flaps) of the Pololu 3pi+ 2040.
//!
//! Follows the official C library (`ir_sensors.c`) and MicroPython driver
//! (`ir_sensors.py`) of pololu-3pi-2040-robot.
//!
//! | Pin       | Function                                         |
//! |-----------|--------------------------------------------------|
//! | GP16      | Bump sensor right                                |
//! | GP17      | Bump sensor left                                 |
//! | GP18..22  | Line sensors 5 (right) .. 1 (left)               |
//! | GP23      | Bump sensor emitters (high = on)                 |
//! | GP26      | Line sensor emitters (high = on), battery ADC    |
//!
//! All seven sensors are QTR-style reflectance sensors: a capacitor is
//! charged, then the time until the pin reads low is measured. More reflected
//! light discharges it faster, so readings are higher on dark surfaces. A
//! PIO1 state machine charges all seven capacitors for 32 µs and then samples
//! the pins every 1 µs for up to 1024 µs, reporting each change of the pin
//! states with a timestamp. Readings are therefore 0..=1024 µs, where 1024
//! ([`TIMEOUT`]) means the pin did not go low in time.
//!
//! Line and bump sensors share the state machine, so only one kind of
//! reading can be in progress at a time (each kind turns on its own emitters
//! and turns off the other ones). As in the official libraries,
//! `start_read()` begins a reading in the background and `read()` finishes
//! it; `read()` starts a reading itself if none of its kind is in progress.
//!
//! # GP26 and the battery
//!
//! [`Battery`](super::battery::Battery) owns GP26 as an ADC input. A line
//! sensor reading drives GP26 high (emitters on) from `start_read()` (or the
//! start of `read()`) until `read()` returns, and then restores the ADC pad
//! configuration. A battery reading in between would measure the emitter
//! drive instead of the battery voltage, so both go through one lock, the one
//! that also guards the state machine:
//!
//! - While `read()` waits for the sensors (about 1.1 ms), it holds the lock,
//!   and a battery reading waits for it to finish.
//! - A line reading started by `start_read()` and not yet finished by
//!   `read()` holds no lock. A battery reading cancels it (emitters off);
//!   `read()` then starts a new one.
//!
//! See [`lock_battery_pin`].

use embassy_rp::gpio::{Flex, Pull};
use embassy_rp::peripherals::{
    PIN_16, PIN_17, PIN_18, PIN_19, PIN_20, PIN_21, PIN_22, PIN_23, PIO1,
};
use embassy_rp::pio::{
    Config, Direction, FifoJoin, InterruptHandler, Pio, ShiftDirection, StateMachine,
};
use embassy_rp::pio_programs::clock_divider::calculate_pio_clock_divider;
use embassy_rp::{Peri, bind_interrupts, pac};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::{Mutex, MutexGuard};
use embassy_time::{Duration, with_timeout};

use super::buttons::{Debouncer, Event};

bind_interrupts!(struct Irqs {
    PIO1_IRQ_0 => InterruptHandler<PIO1>;
});

/// Raw reading of a sensor that did not go low within the measurement window.
pub const TIMEOUT: u16 = 1024;
/// Number of line sensors.
pub const LINE_SENSOR_COUNT: usize = 5;

/// Calibration value meaning "not calibrated" (above any raw reading).
const UNCALIBRATED: u16 = TIMEOUT + 1;
/// Reads per [`LineSensors::calibrate`] call (as in C and MicroPython).
const LINE_CALIBRATION_READINGS: u32 = 10;
/// Reads per [`BumpSensors::calibrate`] call (as in C and MicroPython).
const BUMP_CALIBRATION_READINGS: u32 = 50;

/// The PIO samples once per µs.
const PIO_CLOCK_HZ: u32 = 8_000_000;
/// GP16..GP22: bit 0 is GP16 (bump right), bit 6 is GP22 (line sensor 1).
const SENSOR_PINS: u32 = 7;
/// Line sensor emitter control, shared with the battery ADC.
const LINE_EMITTER_PIN: usize = 26;

/// What the state machine is currently measuring.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Done,
    ReadLine,
    ReadBump,
}

/// The hardware shared by [`LineSensors`] and [`BumpSensors`].
struct Qtr {
    sm: StateMachine<'static, PIO1, 0>,
    /// Program start, to restart a reading
    origin: u8,
    /// GP23: driven high = bump emitters on; input (pulled down) = off
    bump_emitter: Flex<'static>,
    state: State,
    /// GP26 is driven high (line sensor emitters on)
    line_emitter_on: bool,
}

impl Qtr {
    /// Turns on the requested emitters (and off the other ones) and restarts
    /// the state machine.
    fn start(&mut self, state: State, emitters_on: bool) {
        self.line_emitter_on = emitters_on && state == State::ReadLine;
        set_line_emitter(self.line_emitter_on);
        if emitters_on && state == State::ReadBump {
            self.bump_emitter.set_high();
            self.bump_emitter.set_as_output();
        } else {
            self.bump_emitter.set_as_input();
        }

        self.sm.set_enable(false);
        self.sm.clear_fifos();
        self.sm.restart();
        // SAFETY: jumps to the start of our own program while it is stopped
        unsafe { self.sm.exec_jmp(self.origin) };
        self.sm.set_enable(true);
        self.state = state;
    }

    /// Waits for the reading started by [`Self::start`] to finish and returns
    /// the raw readings in pin order (index 0 is GP16). Turns all emitters off.
    async fn finish(&mut self) -> [u16; SENSOR_PINS as usize] {
        let mut readings = [TIMEOUT; SENSOR_PINS as usize];
        // The state machine starts with all pins high (charged)
        let mut last_state = (1 << SENSOR_PINS) - 1;
        let sm = &mut self.sm;
        // A reading takes about 1.1 ms; the timeout only guards against a
        // stuck state machine. On timeout, unfinished sensors read TIMEOUT.
        let _ = with_timeout(Duration::from_millis(5), async {
            loop {
                let data = sm.rx().wait_pull().await;
                if data == u32::MAX {
                    break; // done
                }
                // pin states << 16 | counter (1023 at the start, counts down)
                let time_left = (data & 0xffff) as u16;
                let state = (data >> 16) & ((1 << SENSOR_PINS) - 1);
                let new_zeros = last_state & !state;
                for (i, reading) in readings.iter_mut().enumerate() {
                    if new_zeros & (1 << i) != 0 {
                        *reading = TIMEOUT - time_left;
                    }
                }
                last_state = state;
            }
        })
        .await;

        self.sm.set_enable(false);
        set_line_emitter(false);
        self.line_emitter_on = false;
        self.bump_emitter.set_as_input();
        self.state = State::Done;
        readings
    }

    /// Stops a line sensor reading that has the emitters on, so that GP26 is
    /// an ADC input again. The next `read()` starts a new reading.
    fn cancel_line_read(&mut self) {
        if self.line_emitter_on {
            self.sm.set_enable(false);
            set_line_emitter(false);
            self.line_emitter_on = false;
            self.state = State::Done;
        }
    }

    /// Reads the sensors of the given kind, reusing a reading of that kind
    /// started earlier by `start_read()`.
    async fn read(&mut self, state: State) -> [u16; SENSOR_PINS as usize] {
        if self.state != state {
            self.start(state, true);
        }
        self.finish().await
    }
}

/// Turns the line sensor emitters on (GP26 driven high) or off (GP26 back to
/// an ADC input for the battery measurement, see [`super::battery`]).
fn set_line_emitter(on: bool) {
    let bit = 1 << LINE_EMITTER_PIN;
    let pad = pac::PADS_BANK0.gpio(LINE_EMITTER_PIN);
    let ctrl = pac::IO_BANK0.gpio(LINE_EMITTER_PIN).ctrl();
    if on {
        pac::SIO.gpio_out(0).value_set().write_value(bit);
        pac::SIO.gpio_oe(0).value_set().write_value(bit);
        ctrl.write(|w| w.set_funcsel(pac::io::vals::Gpio0ctrlFuncsel::SIO_0 as _));
        pad.modify(|w| w.set_od(false));
    } else {
        pac::SIO.gpio_oe(0).value_clr().write_value(bit);
        ctrl.write(|w| w.set_funcsel(pac::io::vals::Gpio0ctrlFuncsel::NULL as _));
        // ADC input as configured by `adc::Channel::new_pin`: digital input
        // and output disabled, no pulls
        pad.modify(|w| {
            w.set_ie(false);
            w.set_od(true);
            w.set_pue(false);
            w.set_pde(false);
        });
    }
}

/// The hardware shared by the line sensors, bump sensors and battery
/// measurement. `None` until [`IrSensors::new`]; the battery can be read
/// before that.
static QTR: Mutex<CriticalSectionRawMutex, Option<Qtr>> = Mutex::new(None);

/// Locks the shared hardware. Only for [`LineSensors`] and [`BumpSensors`],
/// which exist only after [`IrSensors::new`].
async fn lock_qtr() -> MutexGuard<'static, CriticalSectionRawMutex, Option<Qtr>> {
    QTR.lock().await
}

/// The initialized hardware behind a [`lock_qtr`] guard.
fn qtr(guard: &mut Option<Qtr>) -> &mut Qtr {
    guard
        .as_mut()
        .expect("IrSensors::new initializes the IR sensors")
}

/// Proof that GP26 is an ADC input (line sensor emitters off) and stays one
/// while this is held. Get it from [`lock_battery_pin`].
pub struct BatteryPinGuard(
    // Held for its `Drop`: unlocks the IR sensors
    #[allow(dead_code)] MutexGuard<'static, CriticalSectionRawMutex, Option<Qtr>>,
);

/// Waits for a line sensor reading in progress in `read()` (at most about
/// 1.1 ms), cancels one started by `start_read()`, and keeps line sensor
/// readings from starting until the guard is dropped. Used by
/// [`Battery`](super::battery::Battery); keep the guard only briefly, since
/// IR sensor readings wait for it.
pub async fn lock_battery_pin() -> BatteryPinGuard {
    let mut guard = QTR.lock().await;
    if let Some(qtr) = guard.as_mut() {
        qtr.cancel_line_read();
    }
    BatteryPinGuard(guard)
}

/// The line and bump sensors, for convenience (like [`Buttons`]).
///
/// [`Buttons`]: super::buttons::Buttons
pub struct IrSensors {
    pub line: LineSensors,
    pub bump: BumpSensors,
}

impl IrSensors {
    /// Sets up PIO1 state machine 0. The peripherals can only be taken once.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pio: Peri<'static, PIO1>,
        bump_right: Peri<'static, PIN_16>,
        bump_left: Peri<'static, PIN_17>,
        line_5: Peri<'static, PIN_18>,
        line_4: Peri<'static, PIN_19>,
        line_3: Peri<'static, PIN_20>,
        line_2: Peri<'static, PIN_21>,
        line_1: Peri<'static, PIN_22>,
        bump_emitter: Peri<'static, PIN_23>,
    ) -> Self {
        let Pio {
            mut common,
            mut sm0,
            ..
        } = Pio::new(pio, Irqs);

        // Based on qtr_sensor_counter.pio of the C library, but charging the
        // capacitors in the PIO (like the MicroPython driver) so that
        // starting a reading does not block. 19 instructions.
        let prg = embassy_rp::pio::program::pio_asm!(
            "mov osr, !null"     // OSR = 32 ones
            "out pins, 7"        // output high ...
            "out pindirs, 7"     // ... on all sensor pins: charge
            "out x, 7"           // X = last pin states: all high
            "set y, 31"
            "charge:"
            "jmp y-- charge [7]" // 32 × 8 cycles = 32 µs
            "out y, 10"          // Y = 1023: counter
            "mov osr, null"
            "out pindirs, 7"     // inputs: start discharging
            // Each iteration takes exactly 8 cycles = 1 µs
            "loop:"
            "in pins, 7"         // ISR = pin states
            "mov osr, y"         // save the counter
            "mov y, isr"
            "jmp x!=y change"
            "mov isr, null"      // unchanged: discard
            "jmp decrement"
            "change:"
            "mov x, y"           // remember the new states
            "in osr, 16"         // autopush: states << 16 | counter
            "decrement:"
            "mov y, osr"         // restore the counter
            "jmp y-- loop"
            "in y, 32"           // Y = 0xFFFFFFFF: autopush "done"
            "idle:"
            "jmp idle"
        );
        let program = common.load_program(&prg.program);

        let pins = [
            common.make_pio_pin(bump_right),
            common.make_pio_pin(bump_left),
            common.make_pio_pin(line_5),
            common.make_pio_pin(line_4),
            common.make_pio_pin(line_3),
            common.make_pio_pin(line_2),
            common.make_pio_pin(line_1),
        ];
        let pins: [_; SENSOR_PINS as usize] = core::array::from_fn(|i| &pins[i]);
        sm0.set_pin_dirs(Direction::In, &pins);

        let mut cfg = Config::default();
        cfg.set_in_pins(&pins);
        cfg.set_out_pins(&pins);
        cfg.shift_in.direction = ShiftDirection::Left;
        cfg.shift_in.auto_fill = true;
        cfg.shift_in.threshold = (SENSOR_PINS + 16) as u8;
        // 8 entries: enough for 7 pin changes and "done", so the state
        // machine never stalls even if the CPU reads late
        cfg.fifo_join = FifoJoin::RxOnly;
        cfg.clock_divider = calculate_pio_clock_divider(PIO_CLOCK_HZ);
        cfg.use_program(&program, &[]);
        sm0.set_config(&cfg);

        let mut bump_emitter = Flex::new(bump_emitter);
        bump_emitter.set_pull(Pull::Down);
        bump_emitter.set_as_input();

        // Not contended: the battery holds the lock only while sampling,
        // without awaiting anything
        *QTR.try_lock().expect("IR sensors in use during setup") = Some(Qtr {
            sm: sm0,
            origin: program.origin,
            bump_emitter,
            state: State::Done,
            line_emitter_on: false,
        });

        Self {
            line: LineSensors::new(),
            bump: BumpSensors::new(),
        }
    }
}

/// The five down-facing line sensors. Index 0 is the left sensor (sensor 1).
pub struct LineSensors {
    /// Minimum raw readings seen during calibration; raw readings at or below
    /// map to 0. Starts at 1025.
    pub cal_min: [u16; LINE_SENSOR_COUNT],
    /// Maximum raw readings seen during calibration; raw readings at or above
    /// map to 1000. Starts at 0.
    pub cal_max: [u16; LINE_SENSOR_COUNT],
}

// Full driver API, like the official libraries; not every method is used yet
#[allow(dead_code)]
impl LineSensors {
    fn new() -> Self {
        Self {
            cal_min: [UNCALIBRATED; LINE_SENSOR_COUNT],
            cal_max: [0; LINE_SENSOR_COUNT],
        }
    }

    /// Resets the calibration: all calibrated readings are 0 afterwards.
    pub fn reset_calibration(&mut self) {
        self.cal_min = [UNCALIBRATED; LINE_SENSOR_COUNT];
        self.cal_max = [0; LINE_SENSOR_COUNT];
    }

    /// Reads the sensors 10 times and widens the calibration range where all
    /// of these readings are outside of it. Call this repeatedly while moving
    /// the sensors over the brightest and darkest expected surfaces.
    pub async fn calibrate(&mut self) {
        let mut tmp_min = [UNCALIBRATED; LINE_SENSOR_COUNT];
        let mut tmp_max = [0; LINE_SENSOR_COUNT];
        for _ in 0..LINE_CALIBRATION_READINGS {
            let readings = self.read().await;
            for i in 0..LINE_SENSOR_COUNT {
                tmp_min[i] = tmp_min[i].min(readings[i]);
                tmp_max[i] = tmp_max[i].max(readings[i]);
            }
        }
        for i in 0..LINE_SENSOR_COUNT {
            self.cal_max[i] = self.cal_max[i].max(tmp_min[i]);
            self.cal_min[i] = self.cal_min[i].min(tmp_max[i]);
        }
    }

    /// Starts a reading in the background, to be finished by [`Self::read`]
    /// or [`Self::read_calibrated`]. Turns off the bump sensor emitters and,
    /// if `emitters_on`, turns on the line sensor emitters (a reading without
    /// them measures ambient light).
    pub async fn start_read(&mut self, emitters_on: bool) {
        qtr(&mut *lock_qtr().await).start(State::ReadLine, emitters_on);
    }

    /// Raw readings, 0..=[`TIMEOUT`] µs, higher on darker surfaces. Finishes
    /// a reading started by [`Self::start_read`] or starts a new one (with
    /// emitters on). Takes about 1.1 ms in the latter case.
    pub async fn read(&mut self) -> [u16; LINE_SENSOR_COUNT] {
        let raw = qtr(&mut *lock_qtr().await).read(State::ReadLine).await;
        // raw[2] is sensor 5 (right), raw[6] is sensor 1 (left)
        core::array::from_fn(|i| raw[SENSOR_PINS as usize - 1 - i])
    }

    /// Calibrated readings: 0 (brightest seen during calibration) ..= 1000
    /// (darkest). All 0 for uncalibrated sensors.
    pub async fn read_calibrated(&mut self) -> [u16; LINE_SENSOR_COUNT] {
        let raw = self.read().await;
        core::array::from_fn(|i| {
            let (min, max, value) = (self.cal_min[i], self.cal_max[i], raw[i]);
            if min >= max || value < min {
                0
            } else if value > max {
                1000
            } else {
                (u32::from(value - min) * 1000 / u32::from(max - min)) as u16
            }
        })
    }
}

/// State of one bump sensor, updated by [`BumpSensors::read`].
///
/// Corresponds to `BumpButton` of the MicroPython driver: [`Self::check`]
/// gives debounced press and release events like a pushbutton.
pub struct BumpButton {
    pressed: bool,
    last_pressed: bool,
    pub debouncer: Debouncer,
}

#[allow(dead_code)]
impl BumpButton {
    const fn new() -> Self {
        Self {
            pressed: false,
            last_pressed: false,
            debouncer: Debouncer::new(),
        }
    }

    /// Pressed according to the latest [`BumpSensors::read`]. Always `false`
    /// before calibration.
    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// The latest [`BumpSensors::read`] changed the pressed state.
    pub fn changed(&self) -> bool {
        self.pressed != self.last_pressed
    }

    /// Debounced press/release event of the latest readings, if any.
    pub fn check(&mut self) -> Option<Event> {
        self.debouncer.update(self.pressed)
    }

    fn update(&mut self, raw: u16, threshold_min: u16, threshold_max: u16) {
        self.last_pressed = self.pressed;
        // Hysteresis: a pressed sensor must drop below the lower threshold
        let threshold = if self.pressed {
            threshold_min
        } else {
            threshold_max
        };
        self.pressed = raw > threshold;
    }
}

/// The two bump sensors behind the front bumper flaps. Index 0 is left.
pub struct BumpSensors {
    pub left: BumpButton,
    pub right: BumpButton,
    /// Once pressed, a raw reading must drop to this or below to count as
    /// released. Starts at 1025 (never pressed).
    pub threshold_min: [u16; 2],
    /// A raw reading above this counts as pressed. Starts at 1025.
    pub threshold_max: [u16; 2],
}

#[allow(dead_code)]
impl BumpSensors {
    fn new() -> Self {
        Self {
            left: BumpButton::new(),
            right: BumpButton::new(),
            threshold_min: [UNCALIBRATED; 2],
            threshold_max: [UNCALIBRATED; 2],
        }
    }

    /// Resets the calibration: no bump sensor counts as pressed afterwards.
    pub fn reset_calibration(&mut self) {
        self.threshold_min = [UNCALIBRATED; 2];
        self.threshold_max = [UNCALIBRATED; 2];
    }

    /// Reads the sensors 50 times and sets the thresholds to 140 % (min) and
    /// 160 % (max) of the average. Call once while the bumpers are not
    /// pressed.
    pub async fn calibrate(&mut self) {
        let mut sum = [0u32; 2];
        for _ in 0..BUMP_CALIBRATION_READINGS {
            let readings = self.read().await;
            for (sum, reading) in sum.iter_mut().zip(readings) {
                *sum += u32::from(reading);
            }
        }
        let percent = |p: u32| sum.map(|s| (s * p / (BUMP_CALIBRATION_READINGS * 100)) as u16);
        self.threshold_min = percent(140);
        self.threshold_max = percent(160);
    }

    /// Starts a reading in the background, to be finished by [`Self::read`].
    /// Turns off the line sensor emitters and, if `emitters_on`, turns on the
    /// bump sensor emitters.
    pub async fn start_read(&mut self, emitters_on: bool) {
        qtr(&mut *lock_qtr().await).start(State::ReadBump, emitters_on);
    }

    /// Raw readings `[left, right]`, 0..=[`TIMEOUT`] µs, higher when pressed.
    /// Also updates the pressed states. Finishes a reading started by
    /// [`Self::start_read`] or starts a new one (with emitters on).
    pub async fn read(&mut self) -> [u16; 2] {
        let raw = qtr(&mut *lock_qtr().await).read(State::ReadBump).await;
        // raw[0] is GP16 (right), raw[1] is GP17 (left)
        let readings = [raw[1], raw[0]];
        self.left
            .update(readings[0], self.threshold_min[0], self.threshold_max[0]);
        self.right
            .update(readings[1], self.threshold_min[1], self.threshold_max[1]);
        readings
    }

    pub fn left_is_pressed(&self) -> bool {
        self.left.is_pressed()
    }

    pub fn right_is_pressed(&self) -> bool {
        self.right.is_pressed()
    }

    pub fn left_changed(&self) -> bool {
        self.left.changed()
    }

    pub fn right_changed(&self) -> bool {
        self.right.changed()
    }
}
