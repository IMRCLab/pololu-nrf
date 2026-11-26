#![no_std]
#![no_main]

use core::fmt::Write as _;

use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::flash::Flash;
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
mod flash_disk;
mod usb_msc;

use crate::board::{
    battery::Battery, display::Display, encoder, motor::init_motors, yellow_led::YellowLed,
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

/// Fixed-size text buffer for formatting without an allocator.
struct TextBuf {
    buf: [u8; 16],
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
        buf: [0; 16],
        len: 0,
    };
    let _ = text.write_fmt(args);
    text
}

/// Draws the battery voltage (top right corner) and the encoder counts into
/// the frame buffer. Call [`Display::flush`] afterwards to show them.
fn draw_status(display: &mut Display, battery_millivolts: u32, (left, right): (i32, i32)) {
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

    // Encoders: one line each
    Rectangle::new(Point::new(0, 32), Size::new(128, 20))
        .into_styled(clear)
        .draw(&mut **display)
        .unwrap();
    for (y, label, count) in [(32, "L", left), (42, "R", right)] {
        let text = format(format_args!("{label}: {count}"));
        Text::with_baseline(text.as_str(), Point::new(0, y), style, Baseline::Top)
            .draw(&mut **display)
            .unwrap();
    }
}

/// How long to wait at boot for a USB host. A host configures the device well
/// within this (typically a few hundred ms); without one, the robot starts
/// after this delay.
const HOST_TIMEOUT: Duration = Duration::from_secs(1);

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let p = embassy_rp::init(Default::default());

    let mut led = YellowLed::new(p.PIN_25);

    let mut disk = flash_disk::FlashDisk::new(Flash::new_blocking(p.FLASH));
    // Without a filesystem the drive still shows up, the host just offers to format it
    let _ = flash_disk::format_if_unformatted(&mut disk).await;
    let _disk = usb_msc::init(spawner, p.USB, disk);

    // The mode is chosen once at boot. Changing it takes a reset.
    if usb_msc::host_connected(HOST_TIMEOUT).await {
        // Drive mode: the host owns the drive, the robot does nothing else
        usb_msc::enable_drive();
        led.on();
        // Keep `led` (dropping it releases the pin, turning the LED off)
        core::future::pending::<()>().await;
    }

    // Robot mode: the firmware owns the drive. The host sees the drive
    // without a medium if the cable is plugged in later.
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

    // test spin; the display shows battery voltage and encoder counts
    const LOOP_PERIOD_MS: u64 = 1;
    const DISPLAY_PERIOD_MS: u64 = 100;
    let mut ticker = Ticker::every(Duration::from_millis(LOOP_PERIOD_MS));
    let mut speed: f32 = 0.0;
    let mut delta: f32 = 0.0001;
    let max_duty = 0.3;
    let mut tick: u64 = 0;
    loop {
        ticker.next().await;
        if tick.is_multiple_of(DISPLAY_PERIOD_MS / LOOP_PERIOD_MS) {
            draw_status(&mut display, battery.millivolts(), encoders.counts());
            // 1 KiB at 20 MHz SPI: roughly 0.5 ms, the ticker catches up afterwards
            let _ = display.flush().await;
        }
        tick += 1;

        speed += delta;
        if speed.abs() >= max_duty {
            delta *= -1.0;
        }
        motors.set_speed(speed, -speed);
    }
}
