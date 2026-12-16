#![no_std]
#![no_main]

use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, Ordering};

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
    pub mod buttons;
    pub mod buzzer;
    pub mod display;
    pub mod encoder;
    pub mod ir_sensors;
    pub mod motor;
    pub mod rgb_leds;
    pub mod yellow_led;
}
/// USB drive in flash with the configuration file and the log
mod storage {
    pub mod config;
    pub mod flash_disk;
    pub mod flash_erase;
    pub mod layout;
    pub mod logger;
    pub mod usb_msc;
    pub mod yaml;
}
use crate::board::{
    battery::Battery,
    buttons::{Buttons, Event},
    buzzer::Buzzer,
    display::Display,
    encoder,
    ir_sensors::{IrSensors, LINE_SENSOR_COUNT, TIMEOUT},
    motor::init_motors,
    rgb_leds::{LED_COUNT, RgbLeds},
    yellow_led::YellowLed,
};
use crate::storage::{
    config::Config,
    flash_disk::FlashDisk,
    layout::{self, FormatStep},
    logger::Logger,
    usb_msc,
};

bind_interrupts!(struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

/// Set on a storage error (formatting, reading the configuration, logging)
static STORAGE_ERROR: AtomicBool = AtomicBool::new(false);

/// Blinks the LED: slowly, or fast after a storage error
#[embassy_executor::task]
async fn led_blink_task(mut led: YellowLed) {
    loop {
        led.toggle();
        let half_period = if STORAGE_ERROR.load(Ordering::Relaxed) {
            100
        } else {
            500
        };
        Timer::after(Duration::from_millis(half_period)).await;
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

/// Shows `lines` alone, centered on the display
async fn show_status(display: &mut Display, lines: &[&str]) {
    const LINE_HEIGHT: i32 = 12;
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    let centered = TextStyleBuilder::new()
        .alignment(Alignment::Center)
        .baseline(Baseline::Middle)
        .build();
    display.clear();
    let top = 32 - (lines.len() as i32 - 1) * LINE_HEIGHT / 2;
    for (i, line) in lines.iter().enumerate() {
        let y = top + i as i32 * LINE_HEIGHT;
        Text::with_text_style(line, Point::new(64, y), style, centered)
            .draw(&mut **display)
            .unwrap();
    }
    let _ = display.flush().await;
}

/// Draws the raw line sensor readings as bars (taller = darker surface) and
/// the bump sensor states (`L`/`R` while pressed) into the frame buffer,
/// below the title, between y = 12 and y = 31.
fn draw_ir_sensors(display: &mut Display, line: [u16; LINE_SENSOR_COUNT], bump: [bool; 2]) {
    const TOP: i32 = 12;
    const HEIGHT: u32 = 19;
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    Rectangle::new(Point::new(0, TOP), Size::new(128, HEIGHT + 1))
        .into_styled(PrimitiveStyle::with_fill(BinaryColor::Off))
        .draw(&mut **display)
        .unwrap();
    for (i, &value) in line.iter().enumerate() {
        let height = u32::from(value.min(TIMEOUT)) * HEIGHT / u32::from(TIMEOUT);
        Rectangle::new(
            Point::new(24 + 12 * i as i32, TOP + (HEIGHT - height) as i32),
            Size::new(8, height.max(1)),
        )
        .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
        .draw(&mut **display)
        .unwrap();
    }
    for (x, label, pressed) in [(4, "L", bump[0]), (118, "R", bump[1])] {
        if pressed {
            Text::with_baseline(label, Point::new(x, TOP + 5), style, Baseline::Top)
                .draw(&mut **display)
                .unwrap();
        }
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

    let mut display = Display::new(p.SPI0, p.PIN_2, p.PIN_3, p.PIN_0, p.PIN_1, p.DMA_CH0, Irqs)
        .await
        .unwrap();

    let mut disk = FlashDisk::new(Flash::new_blocking(p.FLASH));
    // Only the robot formats the drive (fixed layout). Formatting takes about
    // 30 s, with the LED on.
    if !layout::is_valid(&mut disk) {
        led.on();
        let progress = async |step| match step {
            FormatStep::Erasing { block, blocks } => {
                let count = format(format_args!("Block {block}/{blocks}"));
                show_status(&mut display, &["Erasing Flash", count.as_str()]).await;
            }
            FormatStep::Formatting => show_status(&mut display, &["Formatting Flash"]).await,
        };
        if layout::format(&mut disk, progress).await.is_err() {
            STORAGE_ERROR.store(true, Ordering::Relaxed);
        }
        led.off();
        display.clear();
    }
    let disk = usb_msc::init(spawner, p.USB, disk);

    // The mode is chosen once at boot from the power switch. Running with
    // battery power off means USB powers the robot. Changing it takes a reset.
    if !battery.power_on().await {
        // USB mode: the host owns the drive, the robot does nothing else
        usb_msc::enable_drive();
        led.on();
        show_status(&mut display, &["USB Mode"]).await;
        // Keep `led` and `display` (dropping them releases their pins)
        core::future::pending::<()>().await;
    }

    // Robot mode: the firmware owns the drive. A connected host sees the drive
    // without a medium.
    // Held for good: USB doesn't use the drive in robot mode
    let mut disk = disk.lock().await;
    let cfg = Config::load(&mut disk).await.unwrap_or_else(|_| {
        STORAGE_ERROR.store(true, Ordering::Relaxed);
        Config::default()
    });
    // Erases what the previous run logged: ~150 ms per 64 KiB it wrote
    let mut logger = None;
    if cfg.log.enabled && !STORAGE_ERROR.load(Ordering::Relaxed) {
        show_status(&mut display, &["Erasing Log"]).await;
        logger = Logger::start(&mut disk, cfg.log.flush).ok();
        STORAGE_ERROR.store(logger.is_none(), Ordering::Relaxed);
        display.clear();
    }
    spawner.spawn(led_blink_task(led).unwrap());

    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    Text::with_baseline("Hello World!", Point::new(0, 0), style, Baseline::Top)
        .draw(&mut *display)
        .unwrap();
    display.flush().await.unwrap();

    let mut buttons = Buttons::new(p.BOOTSEL, &display);
    let mut rgb_leds = RgbLeds::new(p.PIN_6, &mut display);
    rgb_leds.set_brightness_all(cfg.demo.rgb_brightness);
    let mut last_pressed = None;

    // startup jingle, advanced by `buzzer.update()` in the main loop
    let mut buzzer = Buzzer::new(p.PWM_SLICE3, p.PIN_7);
    if cfg.demo.sound {
        buzzer.play_in_background("!T240 L8 V1 ceg>c");
    }

    // Calibrate the bump sensors while the bumpers are not pressed. The line
    // sensors are shown uncalibrated (raw).
    let IrSensors {
        line: mut line_sensors,
        bump: mut bump_sensors,
    } = IrSensors::new(
        p.PIO1, p.PIN_16, p.PIN_17, p.PIN_18, p.PIN_19, p.PIN_20, p.PIN_21, p.PIN_22, p.PIN_23,
    );
    bump_sensors.calibrate().await;
    let mut line = [0; LINE_SENSOR_COUNT];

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

    // test spin; the display shows battery voltage, line and bump sensors,
    // encoder counts and buttons
    const LOOP_PERIOD_MS: u64 = 1;
    const BUTTON_PERIOD_MS: u64 = 10;
    const IR_PERIOD_MS: u64 = 10;
    const DISPLAY_PERIOD_MS: u64 = 100;
    const LOG_BATTERY_PERIOD_MS: u64 = 1000;
    let mut ticker = Ticker::every(Duration::from_millis(LOOP_PERIOD_MS));
    let mut speed: f32 = 0.0;
    let mut delta: f32 = 0.0001;
    let max_duty = cfg.demo.spin_speed;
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
                    if cfg.demo.sound {
                        buzzer.play_in_background(match name {
                            'A' => "!L16 V1 c",
                            'B' => "!L16 V1 e",
                            _ => "!L16 V1 g",
                        });
                    }
                }
            }
        }
        if tick.is_multiple_of(IR_PERIOD_MS / LOOP_PERIOD_MS) {
            // Each reading takes about 1.1 ms, the ticker catches up afterwards
            line = line_sensors.read().await;
            bump_sensors.read().await;
            for (bump, note) in [
                (&mut bump_sensors.left, "!L16 V1 a"),
                (&mut bump_sensors.right, "!L16 V1 b"),
            ] {
                if bump.check() == Some(Event::Pressed) {
                    buzzer.play_in_background(note);
                }
            }
        }
        if tick.is_multiple_of(DISPLAY_PERIOD_MS / LOOP_PERIOD_MS) {
            let pressed = [
                buttons.a.is_pressed(),
                buttons.b.is_pressed(),
                buttons.c.is_pressed(&display),
            ];
            draw_status(&mut display, battery.millivolts().await, encoders.counts());
            draw_buttons(&mut display, pressed, last_pressed);
            draw_ir_sensors(
                &mut display,
                line,
                [
                    bump_sensors.left_is_pressed(),
                    bump_sensors.right_is_pressed(),
                ],
            );
            // 1 KiB at 20 MHz SPI: roughly 0.5 ms, the ticker catches up afterwards
            let _ = display.flush().await;

            // Rotating rainbow on the RGB LEDs, one full turn every 3.6 s
            let hue = (tick / 10 % 360) as u16;
            for led in 0..LED_COUNT {
                rgb_leds.set_hsv(led, hue + (led * 360 / LED_COUNT) as u16, 255, 255);
            }
            rgb_leds.show(&mut display);
        }
        if let Some(log) = &mut logger {
            // Stops logging after a flash error or when LOG.BIN is full
            let mut result = Ok(());
            if tick.is_multiple_of(cfg.log.period_ms / LOOP_PERIOD_MS) {
                let (pwm_left, pwm_right) = motors.pwm();
                let (encoder_left, encoder_right) = encoders.counts();
                result = log.motors(pwm_left, pwm_right, encoder_left, encoder_right);
            }
            if tick.is_multiple_of(LOG_BATTERY_PERIOD_MS / LOOP_PERIOD_MS) {
                let millivolts = battery.millivolts().await;
                result = result.and(log.battery(millivolts.min(u16::MAX.into()) as u16));
            }
            if result.is_err() {
                logger = None;
                STORAGE_ERROR.store(true, Ordering::Relaxed);
            }
        }
        tick += 1;

        if max_duty > 0.0 {
            speed += delta;
            if speed.abs() >= max_duty {
                delta *= -1.0;
            }
            motors.set_speed(speed, -speed);
        }
    }
}
