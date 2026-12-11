#![no_std]
#![no_main]

use core::fmt::Write as _;

use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::flash::Flash;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{DMA_CH0, I2C0};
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
    pub mod buttons;
    pub mod buzzer;
    pub mod display;
    pub mod encoder;
    pub mod imu;
    pub mod motor;
    pub mod rgb_leds;
    pub mod yellow_led;
}
/// USB drive in flash
mod storage {
    pub mod flash_disk;
    pub mod usb_msc;
}
use crate::board::{
    battery::Battery,
    buttons::{Buttons, Event},
    buzzer::Buzzer,
    display::Display,
    encoder,
    imu::{attitude_task, imu_task, latest_attitude},
    motor::init_motors,
    rgb_leds::{LED_COUNT, RgbLeds},
    yellow_led::YellowLed,
};
use crate::storage::{flash_disk::FlashDisk, usb_msc};

bind_interrupts!(struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
    I2C0_IRQ => i2c::InterruptHandler<I2C0>;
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
    buf: [u8; 24],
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
        buf: [0; 24],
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

/// Draws the current button states and the last pressed button into the
/// bottom line of the frame buffer, e.g. `Btn: A-C  Last: C`.
fn draw_buttons(display: &mut Display, pressed: [bool; 3], last: Option<char>) {
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    Rectangle::new(Point::new(0, 54), Size::new(128, 10))
        .into_styled(PrimitiveStyle::with_fill(BinaryColor::Off))
        .draw(&mut **display)
        .unwrap();
    let [a, b, c] = [('A', pressed[0]), ('B', pressed[1]), ('C', pressed[2])]
        .map(|(name, on)| if on { name } else { '-' });
    let text = format(format_args!(
        "Btn: {a}{b}{c}  Last: {}",
        last.unwrap_or('-')
    ));
    Text::with_baseline(text.as_str(), Point::new(0, 54), style, Baseline::Top)
        .draw(&mut **display)
        .unwrap();
}

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let p = embassy_rp::init(Default::default());

    let mut led = YellowLed::new(p.PIN_25);
    let mut battery = Battery::new(p.ADC, p.PIN_26);

    usb_msc::init(spawner, p.USB, FlashDisk::new(Flash::new_blocking(p.FLASH)));

    // The mode is chosen once at boot from the power switch. Running with
    // battery power off means USB powers the robot. Changing it takes a reset.
    if !battery.power_on() {
        // USB mode: the host owns the drive, the robot does nothing else
        usb_msc::enable_drive();
        led.on();
        // Keep `led` (dropping it releases the pin, turning the LED off)
        core::future::pending::<()>().await;
    }

    // Robot mode: a connected host sees the drive without a medium
    spawner.spawn(led_blink_task(led).unwrap());

    let mut display = Display::new(p.SPI0, p.PIN_2, p.PIN_3, p.PIN_0, p.PIN_1, p.DMA_CH0, Irqs)
        .await
        .unwrap();

    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    // Keep the right side of the top row free for the battery voltage.
    Text::with_baseline("3pi+ 2040", Point::new(0, 0), style, Baseline::Top)
        .draw(&mut *display)
        .unwrap();
    display.flush().await.unwrap();

    let i2c = I2c::new_async(
        p.I2C0,
        p.PIN_5, // SCL
        p.PIN_4, // SDA
        Irqs,
        Default::default(),
    );
    spawner.spawn(imu_task(i2c).unwrap());
    spawner.spawn(attitude_task().unwrap());

    let mut buttons = Buttons::new(p.BOOTSEL, &display);
    let mut rgb_leds = RgbLeds::new(p.PIN_6, &mut display);
    rgb_leds.set_brightness_all(4);
    let mut last_pressed = None;

    // startup jingle, advanced by `buzzer.update()` in the main loop
    let mut buzzer = Buzzer::new(p.PWM_SLICE3, p.PIN_7);
    buzzer.play_in_background("!T240 L8 V1 ceg>c");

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

    // test spin; the display shows battery voltage, encoder counts and buttons
    const LOOP_PERIOD_MS: u64 = 1;
    const BUTTON_PERIOD_MS: u64 = 10;
    const DISPLAY_PERIOD_MS: u64 = 100;
    let mut ticker = Ticker::every(Duration::from_millis(LOOP_PERIOD_MS));
    let mut speed: f32 = 0.0;
    let mut delta: f32 = 0.0001;
    let max_duty = 0.3;
    let mut tick: u64 = 0;
    loop {
        ticker.next().await;
        buzzer.update();
        if tick.is_multiple_of(BUTTON_PERIOD_MS / LOOP_PERIOD_MS) {
            // Button C must be read between display transfers (shared D/C pin)
            let events = [
                ('A', buttons.a.check()),
                ('B', buttons.b.check()),
                ('C', buttons.c.check(&display)),
            ];
            for (name, event) in events {
                if event == Some(Event::Pressed) {
                    last_pressed = Some(name);
                    // a short tone per button
                    buzzer.play_in_background(match name {
                        'A' => "!L16 V1 c",
                        'B' => "!L16 V1 e",
                        _ => "!L16 V1 g",
                    });
                }
            }
        }
        if tick.is_multiple_of(DISPLAY_PERIOD_MS / LOOP_PERIOD_MS) {
            Rectangle::new(Point::new(0, 16), Size::new(128, 10))
                .into_styled(PrimitiveStyle::with_fill(BinaryColor::Off))
                .draw(&mut *display)
                .unwrap();

            let imu_text = match latest_attitude().await {
                Some(attitude)
                    if Instant::now().duration_since(attitude.timestamp)
                        <= Duration::from_millis(100) =>
                {
                    format(format_args!(
                        "R:{:.0} P:{:.0} Y:{:.0}",
                        attitude.roll_deg, attitude.pitch_deg, attitude.yaw_deg,
                    ))
                }
                Some(_) => format(format_args!("RPY: stale")),
                None => format(format_args!("RPY: waiting")),
            };

            Text::with_baseline(imu_text.as_str(), Point::new(0, 16), style, Baseline::Top)
                .draw(&mut *display)
                .unwrap();

            let pressed = [
                buttons.a.is_pressed(),
                buttons.b.is_pressed(),
                buttons.c.is_pressed(&display),
            ];
            draw_status(&mut display, battery.millivolts(), encoders.counts());
            draw_buttons(&mut display, pressed, last_pressed);
            // 1 KiB at 20 MHz SPI: roughly 0.5 ms, the ticker catches up afterwards
            let _ = display.flush().await;

            // Rotating rainbow on the RGB LEDs, one full turn every 3.6 s
            let hue = (tick / 10 % 360) as u16;
            for led in 0..LED_COUNT {
                rgb_leds.set_hsv(led, hue + (led * 360 / LED_COUNT) as u16, 255, 255);
            }
            rgb_leds.show(&mut display);
        }
        tick += 1;

        speed += delta;
        if speed.abs() >= max_duty {
            delta *= -1.0;
        }
        motors.set_speed(speed, -speed);
    }
}
