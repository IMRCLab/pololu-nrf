#![no_std]
#![no_main]

use core::fmt::Write as _;

use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::DMA_CH0;
use embassy_time::{Duration, Ticker, Timer};
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};

use embassy_rp::pwm::{Config as PwmConfig, Pwm};
use panic_halt as _;

mod board {
    pub mod battery;
    pub mod display;
    pub mod encoder;
    pub mod motor;
    pub mod yellow_led;
}
use crate::board::{
    battery::Battery, display::Display, encoder, motor::init_motors, yellow_led::YellowLed,
};

mod robot {
    pub mod control;
    pub mod params;
}
use crate::robot::{
    control::{Control, Tuning},
    params::POLOLU_3PI,
};

const TUNING: Tuning = Tuning {
    kp: 0.01,
    ki: 0.2,
    filter_hz: 10.0,
};

bind_interrupts!(struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

#[embassy_executor::task]
async fn led_blink_task(mut led: YellowLed) {
    loop {
        led.toggle();
        Timer::after(Duration::from_millis(500)).await;
    }
}

/// Characters per display line: 128 px / 6 px (FONT_6X10)
const LINE_CHARS: usize = 21;

/// Fixed-size text buffer for formatting without an allocator, one display line long.
struct TextBuf {
    buf: [u8; LINE_CHARS],
    len: usize,
}

impl core::fmt::Write for TextBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let dst = self.buf.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        dst.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl TextBuf {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

/// Writes formatted text into a fresh [`TextBuf`].
fn format(args: core::fmt::Arguments) -> TextBuf {
    let mut text = TextBuf {
        buf: [0; LINE_CHARS],
        len: 0,
    };
    let _ = text.write_fmt(args);
    text
}

/// Draws the battery voltage (top right corner), the encoder counts and the
/// measured wheel speeds (rad/s) into the frame buffer. Call [`Display::flush`]
/// afterwards to show them.
fn draw_status(
    display: &mut Display,
    battery_millivolts: u32,
    (left, right): (i32, i32),
    (speed_left, speed_right): (f32, f32),
) {
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    let right_top = TextStyleBuilder::new()
        .alignment(Alignment::Right)
        .baseline(Baseline::Top)
        .build();
    let clear = PrimitiveStyle::with_fill(BinaryColor::Off);

    // Battery: area wide enough for "XX.XX V", rounded to 10 mV
    Rectangle::new(Point::new(128 - 7 * 6, 0), Size::new(7 * 6, 10))
        .into_styled(clear)
        .draw(&mut **display)
        .unwrap();
    let centivolts = (battery_millivolts + 5) / 10;
    let text = format(format_args!(
        "{}.{:02} V",
        centivolts / 100,
        centivolts % 100
    ));
    Text::with_text_style(text.as_str(), Point::new(127, 0), style, right_top)
        .draw(&mut **display)
        .unwrap();

    // Encoders: one line each, then both speeds on one line
    Rectangle::new(Point::new(0, 32), Size::new(128, 30))
        .into_styled(clear)
        .draw(&mut **display)
        .unwrap();
    for (y, label, count) in [(32, "L", left), (42, "R", right)] {
        let text = format(format_args!("{label}: {count}"));
        Text::with_baseline(text.as_str(), Point::new(0, y), style, Baseline::Top)
            .draw(&mut **display)
            .unwrap();
    }
    let text = format(format_args!("w {speed_left:.1} {speed_right:.1} rad/s"));
    Text::with_baseline(text.as_str(), Point::new(0, 52), style, Baseline::Top)
        .draw(&mut **display)
        .unwrap();
}

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let p = embassy_rp::init(Default::default());

    let led = YellowLed::new(p.PIN_25);
    spawner.spawn(led_blink_task(led).unwrap());

    let mut display = Display::new(p.SPI0, p.PIN_2, p.PIN_3, p.PIN_0, p.PIN_1, p.DMA_CH0, Irqs)
        .await
        .unwrap();

    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    Text::with_baseline("Hello World!", Point::new(0, 0), style, Baseline::Top)
        .draw(&mut *display)
        .unwrap();
    Text::with_baseline("Pololu 3pi+ 2040", Point::new(0, 16), style, Baseline::Top)
        .draw(&mut *display)
        .unwrap();
    display.flush().await.unwrap();

    let mut battery = Battery::new(p.ADC, p.PIN_26);
    let encoders = encoder::Encoders::new(p.PIO0, p.PIN_12, p.PIN_13, p.PIN_8, p.PIN_9);

    let direction_left = Output::new(p.PIN_11, Level::Low);
    let direction_right = Output::new(p.PIN_10, Level::Low);
    let pwm_left = p.PIN_15;
    let pwm_right = p.PIN_14;

    let mut pwm_config = PwmConfig::default();
    pwm_config.top = 10_000;

    let pwm = Pwm::new_output_ab(p.PWM_SLICE7, pwm_right, pwm_left, pwm_config.clone());

    let (pwm_right, pwm_left) = pwm.split();

    let mut motors = init_motors(
        pwm_left.expect("left motor PWM channel missing"),
        pwm_right.expect("right motor PWM channel missing"),
        direction_left,
        direction_right,
    );

    motors.stop();

    // test spin
    // the display shows battery voltage and encoder counts
    const LOOP_PERIOD_MS: u64 = 1;
    const DISPLAY_PERIOD_MS: u64 = 100;
    const DT: f32 = LOOP_PERIOD_MS as f32 / 1000.0;
    let mut control = Control::new(&POLOLU_3PI, &TUNING, DT, encoders.counts());
    let mut ticker = Ticker::every(Duration::from_millis(LOOP_PERIOD_MS));
    let mut omega: f32 = 0.0; // rad/s
    let mut delta: f32 = 0.01; // rad/s per tick
    let max_omega = 30.0;
    let mut tick: u64 = 0;
    loop {
        ticker.next().await;
        if tick.is_multiple_of(DISPLAY_PERIOD_MS / LOOP_PERIOD_MS) {
            draw_status(
                &mut display,
                battery.millivolts(),
                encoders.counts(),
                control.speeds(),
            );
            // 1 KiB at 20 MHz SPI: roughly 0.5 ms, the ticker catches up afterwards
            let _ = display.flush().await;
        }
        tick += 1;

        omega += delta;
        if omega.abs() >= max_omega {
            delta *= -1.0;
        }
        let (duty_left, duty_right) = control.update(0.0, omega, encoders.counts());
        motors.set_speed(duty_left, duty_right);
    }
}
