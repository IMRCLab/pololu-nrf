#![no_std]
#![no_main]

use core::cell::{Cell, RefCell};
use core::fmt::Write as _;

use embassy_futures::select::{Either3, select3};
use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::flash::Flash;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::DMA_CH0;
use embassy_time::{Duration, Instant, Ticker, Timer};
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
mod config;
mod flash_disk;
mod flash_erase;
mod layout;
mod logger;
mod usb_msc;

use crate::board::{
    battery::Battery,
    display::Display,
    encoder::{self, Encoders},
    motor::{MotorController, init_motors},
    yellow_led::YellowLed,
};
use crate::config::Config;
use crate::logger::Logger;

bind_interrupts!(struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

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

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let p = embassy_rp::init(Default::default());

    let mut led = YellowLed::new(p.PIN_25);
    let mut battery = Battery::new(p.ADC, p.PIN_26);

    let mut disk = flash_disk::FlashDisk::new(Flash::new_blocking(p.FLASH));
    // Only the robot formats the drive (fixed layout for the log). Formatting
    // takes about 30 s, with the LED on.
    let mut storage_ok = true;
    if !layout::is_valid(&mut disk) {
        led.on();
        storage_ok = layout::format(&mut disk).await.is_ok();
        led.off();
    }
    let disk = usb_msc::init(spawner, p.USB, disk);

    // The mode is chosen once at boot from the power switch. Running with
    // battery power off means USB powers the robot. Changing it takes a reset.
    if !battery.power_on() {
        // Drive mode: the host owns the drive, the robot does nothing else
        usb_msc::enable_drive();
        led.on();
        // Keep `led` (dropping it releases the pin, turning the LED off)
        core::future::pending::<()>().await;
    }

    // Robot mode: the firmware owns the drive (configuration, logs). The host
    // sees the drive without a medium if the cable is plugged in.
    // Held for good: USB doesn't use the drive in robot mode
    let mut disk = disk.lock().await;
    let config = match flash_disk::mount(&mut disk).await {
        Ok(fs) => Config::load(&fs).await,
        Err(_) => {
            storage_ok = false;
            Config::default()
        }
    };
    // Erases what the previous run logged: ~150 ms per 64 KiB it wrote
    let mut logger = match config.log && storage_ok {
        true => Logger::start(&mut disk, config.log_flush).ok(),
        false => None,
    };
    let storage_error = Cell::new(!storage_ok || (config.log && logger.is_none()));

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

    // Shared by the control loop (sets speeds, shows the battery) and the log
    let motors = RefCell::new(motors);
    let battery = RefCell::new(battery);
    let log = log(
        &mut logger,
        &motors,
        &encoders,
        &battery,
        config.log_period,
        &storage_error,
    );
    let test_spin = test_spin(&motors, &mut display, &encoders, &battery);
    match select3(blink(led, &storage_error), log, test_spin).await {
        Either3::First(never) | Either3::Second(never) | Either3::Third(never) => never,
    }
}

/// Test spin; the display shows battery voltage and encoder counts
async fn test_spin(
    motors: &RefCell<MotorController>,
    display: &mut Display,
    encoders: &Encoders,
    battery: &RefCell<Battery>,
) -> ! {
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
            let millivolts = battery.borrow_mut().millivolts();
            draw_status(display, millivolts, encoders.counts());
            // 1 KiB at 20 MHz SPI: roughly 0.5 ms, the ticker catches up afterwards
            let _ = display.flush().await;
        }
        tick += 1;

        speed += delta;
        if speed.abs() >= max_duty {
            delta *= -1.0;
        }
        motors.borrow_mut().set_speed(speed, -speed);
    }
}

/// Logs the applied motor PWM and the encoder counts every `motors_period`,
/// and the battery voltage every second. Stops logging after a write error or
/// when the log is full.
async fn log(
    logger: &mut Option<Logger<'_>>,
    motors: &RefCell<MotorController>,
    encoders: &Encoders,
    battery: &RefCell<Battery>,
    motors_period: Duration,
    storage_error: &Cell<bool>,
) -> ! {
    const BATTERY_PERIOD: Duration = Duration::from_secs(1);
    let mut ticker = Ticker::every(motors_period);
    let mut next_battery = Instant::now();
    loop {
        ticker.next().await;
        let Some(log) = logger else { continue };
        let (pwm_left, pwm_right) = motors.borrow().pwm();
        let (encoder_left, encoder_right) = encoders.counts();
        let mut result = log.motors(pwm_left, pwm_right, encoder_left, encoder_right);
        if Instant::now() >= next_battery {
            next_battery += BATTERY_PERIOD;
            let millivolts = battery.borrow_mut().millivolts();
            result = result.and(log.battery(millivolts.min(u16::MAX.into()) as u16));
        }
        if result.is_err() {
            *logger = None;
            storage_error.set(true);
        }
    }
}

/// Blinks the LED: slowly, or fast after a storage error (filesystem, log)
async fn blink(mut led: YellowLed, storage_error: &Cell<bool>) -> ! {
    loop {
        led.toggle();
        let half_period = if storage_error.get() { 100 } else { 500 };
        Timer::after(Duration::from_millis(half_period)).await;
    }
}
