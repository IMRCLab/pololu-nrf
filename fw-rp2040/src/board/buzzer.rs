//! Buzzer of the Pololu 3pi+ 2040 on GP7 (PWM slice 3, channel B).
//!
//! Modeled after the official MicroPython driver
//! (pololu-3pi-2040-robot/micropython_demo/pololu_3pi_2040_robot/buzzer.py)
//! and Pololu's C/C++ buzzer library (pololu-buzzer-arduino, `PololuBuzzer`):
//!
//! - [`Buzzer::play_frequency`] / [`Buzzer::play_note`] start a tone that
//!   lasts until [`Buzzer::off`]; [`Buzzer::play_tone`] plays one for a given
//!   time.
//! - [`Buzzer::play`] plays a music string and returns when it is done.
//! - [`Buzzer::play_in_background`] starts a music string;
//!   [`Buzzer::update`] must then be called regularly (every millisecond or
//!   so) to advance it. This corresponds to the C library's `PLAY_CHECK` mode
//!   and replaces the MicroPython timer callback: `update` returns each note
//!   as it starts.
//!
//! # Music strings
//!
//! The same language as both official libraries (case-insensitive; spaces
//! and unknown characters are ignored):
//!
//! | Command      | Meaning |
//! |--------------|---------|
//! | `a`–`g`      | Note. Followed by `+`/`#` (sharp) or `-` (flat), an optional duration (`4` = quarter, `8` = eighth, …), and optional dots (each adds half of the previous addition) |
//! | `r`          | Rest, takes a duration like a note |
//! | `>` / `<`    | Play the next note one octave higher / lower |
//! | `o<n>`       | Set the octave (default 4; `o4a` is 440 Hz) |
//! | `l<n>`       | Set the default duration (default 4) |
//! | `t<n>`       | Set the tempo in quarter notes per minute (default 120) |
//! | `v<n>`       | Set the volume, 0–15 (default 15) |
//! | `ms` / `ml`  | Staccato (notes sound for half their duration) / legato (default) |
//! | `!`          | Reset octave, tempo, duration, volume and staccato to the defaults |
//!
//! Example: `"!T240 L8 MS a gafaeada c+adaeafa"`.

use embassy_rp::Peri;
use embassy_rp::clocks::clk_sys_freq;
use embassy_rp::peripherals::{PIN_7, PWM_SLICE3};
use embassy_rp::pwm::{Config as PwmConfig, Pwm};
use embassy_time::{Duration, Instant, Timer};
use fixed::FixedU16;
use fixed::types::extra::U4;

/// PWM duty cycle for each volume 0–15, in 1/256 of the period (128 = 50 %).
/// Same table as the MicroPython driver.
pub const VOLUME_LEVELS: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 24, 32, 64, 128];

/// Highest volume.
pub const MAX_VOLUME: u8 = 15;

/// Lowest frequency the buzzer plays; lower ones are raised to it (as in the
/// C library).
pub const MIN_FREQUENCY: u32 = 40;

/// Highest frequency the buzzer plays; higher ones are lowered to it (as in
/// the C library).
pub const MAX_FREQUENCY: u32 = 10_000;

/// Frequencies of C0 to B0 in mHz; each octave above doubles them.
const OCTAVE_0_MILLIHERTZ: [u32; 12] = [
    16352, 17324, 18354, 19445, 20602, 21827, 23125, 24500, 25957, 27500, 29135, 30868,
];

/// Frequency in Hz of a note number `octave * 12 + key`, where key 0 is C
/// and 11 is B (A4 = 57 = 440 Hz), as in the official libraries.
pub fn note_frequency(note: u8) -> u32 {
    // octaves above 10 are beyond MAX_FREQUENCY anyway
    let octave = (note / 12).min(10);
    let millihertz = OCTAVE_0_MILLIHERTZ[usize::from(note % 12)] << octave;
    (millihertz + 500) / 1000
}

/// One note (or rest) of a [`Melody`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    /// Note number `octave * 12 + key` (see [`note_frequency`]), or `None`
    /// for a rest.
    pub note: Option<u8>,
    /// How long the note (or rest) lasts.
    pub duration: Duration,
    /// Volume 0–15 (0 for a rest).
    pub volume: u8,
    /// Start of the note since the beginning of the melody, in units of
    /// 1/20160 of a quarter note (as `beats` in the MicroPython driver).
    pub beat: u32,
}

impl Note {
    /// Frequency in Hz, or 0 for a rest.
    pub fn frequency(&self) -> u32 {
        self.note.map_or(0, note_frequency)
    }
}

/// Iterator over the notes of a music string (see the module docs).
///
/// Unlike the MicroPython driver, which converts the whole string into lists
/// first, the notes are parsed one at a time, so no allocation is needed.
#[derive(Clone, Debug)]
pub struct Melody<'a> {
    music: &'a [u8],
    pos: usize,
    octave: i32,
    volume: u8,
    staccato: bool,
    tempo: u32,
    default_duration: u32,
    elapsed_beats: u32,
    /// Second half of a staccato note.
    pending_rest: Option<Note>,
}

/// Beat units per quarter note (divisible by 1–9, 12, 14, …).
const BEATS_PER_QUARTER: u32 = 20160;

impl<'a> Melody<'a> {
    pub fn new(music: &'a str) -> Self {
        let mut melody = Self {
            music: music.as_bytes(),
            pos: 0,
            octave: 0,
            volume: 0,
            staccato: false,
            tempo: 0,
            default_duration: 0,
            elapsed_beats: 0,
            pending_rest: None,
        };
        melody.reset();
        melody
    }

    /// Restores the defaults (the `!` command).
    fn reset(&mut self) {
        self.octave = 4;
        self.volume = MAX_VOLUME;
        self.staccato = false;
        self.tempo = 120;
        self.default_duration = 4;
    }

    fn peek(&self) -> Option<u8> {
        self.music.get(self.pos).map(|c| c.to_ascii_lowercase())
    }

    fn number(&mut self) -> u32 {
        let mut value: u32 = 0;
        while let Some(c @ b'0'..=b'9') = self.peek() {
            value = value.saturating_mul(10).saturating_add(u32::from(c - b'0'));
            self.pos += 1;
        }
        value
    }
}

impl Iterator for Melody<'_> {
    type Item = Note;

    fn next(&mut self) -> Option<Note> {
        if let Some(rest) = self.pending_rest.take() {
            return Some(rest);
        }
        let mut octave_boost = 0;
        loop {
            let c = self.peek()?;
            self.pos += 1;
            let key = match c {
                b'c' => Some(0),
                b'd' => Some(2),
                b'e' => Some(4),
                b'f' => Some(5),
                b'g' => Some(7),
                b'a' => Some(9),
                b'b' => Some(11),
                b'r' => None,
                b'>' => {
                    octave_boost += 1;
                    continue;
                }
                b'<' => {
                    octave_boost -= 1;
                    continue;
                }
                b't' => {
                    self.tempo = self.number().clamp(1, 10_000);
                    continue;
                }
                b'v' => {
                    self.volume = self.number().min(MAX_VOLUME.into()) as u8;
                    continue;
                }
                b'o' => {
                    self.octave = self.number().min(10) as i32;
                    continue;
                }
                b'l' => {
                    self.default_duration = self.number().clamp(1, 2000);
                    continue;
                }
                b'm' => {
                    self.staccato = self.peek() == Some(b's');
                    self.pos += 1;
                    continue;
                }
                b'!' => {
                    self.reset();
                    octave_boost = 0;
                    continue;
                }
                _ => continue,
            };

            let mut accidentals = 0;
            loop {
                match self.peek() {
                    Some(b'+' | b'#') => accidentals += 1,
                    Some(b'-') => accidentals -= 1,
                    _ => break,
                }
                self.pos += 1;
            }

            let duration_type = match self.number() {
                n @ 1..=2000 => n,
                _ => self.default_duration,
            };
            // a duration of 1/duration_type of a whole note
            let mut micros = 240_000_000 / (self.tempo * duration_type);
            let mut beats = 4 * BEATS_PER_QUARTER / duration_type;
            let (mut dot_micros, mut dot_beats) = (micros / 2, beats / 2);
            while self.peek() == Some(b'.') {
                self.pos += 1;
                micros += dot_micros;
                beats += dot_beats;
                dot_micros /= 2;
                dot_beats /= 2;
            }

            let note = key.map(|key| {
                let n = (self.octave + octave_boost) * 12 + key + accidentals;
                n.clamp(0, 127) as u8
            });
            let volume = if note.is_some() { self.volume } else { 0 };
            let beat = self.elapsed_beats;

            if self.staccato {
                micros /= 2;
                beats /= 2;
                self.pending_rest = Some(Note {
                    note: None,
                    duration: Duration::from_micros(micros.into()),
                    volume: 0,
                    beat: beat + beats,
                });
                self.elapsed_beats += 2 * beats;
            } else {
                self.elapsed_beats += beats;
            }

            return Some(Note {
                note,
                duration: Duration::from_micros(micros.into()),
                volume,
                beat,
            });
        }
    }
}

/// The buzzer, driven by PWM: the frequency sets the pitch, the duty cycle
/// the volume.
pub struct Buzzer {
    pwm: Pwm<'static>,
    config: PwmConfig,
    /// Melody started by [`Buzzer::play_in_background`].
    melody: Option<Melody<'static>>,
    /// When the next note of `melody` is due.
    next_note_at: Instant,
}

// Full driver API, like the official libraries; not every method is used yet
#[allow(dead_code)]
impl Buzzer {
    /// Takes GP7 and its PWM slice; the buzzer starts silent.
    pub fn new(slice: Peri<'static, PWM_SLICE3>, pin: Peri<'static, PIN_7>) -> Self {
        let config = PwmConfig::default();
        Self {
            pwm: Pwm::new_output_b(slice, pin, config.clone()),
            config,
            melody: None,
            next_note_at: Instant::from_ticks(0),
        }
    }

    /// Sets the PWM to `frequency` (Hz, clamped to
    /// [`MIN_FREQUENCY`]..=[`MAX_FREQUENCY`]) and `volume` (0–15); a
    /// frequency or volume of 0 silences the buzzer.
    fn set_tone(&mut self, frequency: u32, volume: u8) {
        let level = u32::from(VOLUME_LEVELS[usize::from(volume.min(MAX_VOLUME))]);
        if frequency == 0 || level == 0 {
            self.config.compare_b = 0;
        } else {
            let frequency = u64::from(frequency.clamp(MIN_FREQUENCY, MAX_FREQUENCY));
            // period in 1/16 system clock cycles = divider (in 1/16) * (top + 1)
            let period = u64::from(clk_sys_freq()) * 16 / frequency;
            let divider = period.div_ceil(1 << 16).clamp(16, 0xFFF);
            let wrap = (period / divider).clamp(1, 1 << 16);
            self.config.divider = FixedU16::<U4>::from_bits(divider as u16);
            self.config.top = (wrap - 1) as u16;
            self.config.compare_b = (wrap * u64::from(level) / 256) as u16;
        }
        self.pwm.set_config(&self.config);
    }

    /// Plays a tone until [`Buzzer::off`] (or the next tone). Stops a
    /// background melody.
    pub fn play_frequency(&mut self, frequency: u32, volume: u8) {
        self.melody = None;
        self.set_tone(frequency, volume);
    }

    /// Plays note number `octave * 12 + key` (see [`note_frequency`]) until
    /// [`Buzzer::off`]. Stops a background melody.
    pub fn play_note(&mut self, note: u8, volume: u8) {
        self.play_frequency(note_frequency(note), volume);
    }

    /// Plays a tone for `duration`, then turns the buzzer off.
    pub async fn play_tone(&mut self, frequency: u32, duration: Duration, volume: u8) {
        self.play_frequency(frequency, volume);
        Timer::after(duration).await;
        self.off();
    }

    /// 200 Hz at full volume until [`Buzzer::off`], like the MicroPython
    /// driver's `on()`.
    pub fn on(&mut self) {
        self.play_frequency(200, MAX_VOLUME);
    }

    /// Silences the buzzer and stops a background melody.
    pub fn off(&mut self) {
        self.play_frequency(0, 0);
    }

    /// 440 Hz for 100 ms, like the MicroPython driver's `beep()`.
    pub async fn beep(&mut self) {
        self.play_tone(440, Duration::from_millis(100), MAX_VOLUME)
            .await;
    }

    /// Plays a music string (see the module docs) and returns when it is
    /// done. If the future is dropped early, call [`Buzzer::off`].
    pub async fn play(&mut self, music: &str) {
        self.melody = None;
        let mut next = Instant::now();
        for note in Melody::new(music) {
            self.set_tone(note.frequency(), note.volume);
            next += note.duration;
            Timer::at(next).await;
        }
        self.off();
    }

    /// Starts playing a music string (see the module docs), replacing the
    /// current melody. Call [`Buzzer::update`] regularly to play it.
    pub fn play_in_background(&mut self, music: &'static str) {
        self.melody = Some(Melody::new(music));
        self.next_note_at = Instant::now();
        self.update();
    }

    /// Advances the background melody; call it at least every millisecond or
    /// so while [`Buzzer::is_playing`]. Returns the note that started, if
    /// any (like the MicroPython driver's callback).
    pub fn update(&mut self) -> Option<Note> {
        let now = Instant::now();
        let melody = self.melody.as_mut()?;
        if now < self.next_note_at {
            return None;
        }
        match melody.next() {
            Some(note) => {
                // schedule from the previous due time, so the melody keeps
                // its tempo even if update() is called late
                self.next_note_at += note.duration;
                self.set_tone(note.frequency(), note.volume);
                Some(note)
            }
            None => {
                self.off();
                None
            }
        }
    }

    /// Whether a background melody is playing.
    pub fn is_playing(&self) -> bool {
        self.melody.is_some()
    }
}
