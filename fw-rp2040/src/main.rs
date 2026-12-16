#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, Ordering};

use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::flash::Flash;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::DMA_CH0;
use embassy_rp::pwm::{Config as PwmConfig, Pwm};
use embassy_time::{Duration, Timer};
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::BinaryColor,
    prelude::*,
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};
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
/// USB drive in flash with the configuration file
mod storage {
    pub mod config;
    pub mod flash_disk;
    pub mod flash_erase;
    pub mod layout;
    pub mod usb_msc;
    pub mod yaml;
}
mod demos;
mod menu;
mod robot;
mod ui;

use crate::board::{
    battery::Battery, buttons::Buttons, buzzer::Buzzer, display::Display, encoder,
    ir_sensors::IrSensors, motor::init_motors, rgb_leds::RgbLeds, yellow_led::YellowLed,
};
use crate::robot::Robot;
use crate::storage::{
    config::Config,
    flash_disk::FlashDisk,
    layout::{self, FormatStep},
    usb_msc,
};

bind_interrupts!(struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

/// Set on a storage error (formatting, reading the configuration)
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
                let count = ui::format(format_args!("Block {block}/{blocks}"));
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
    let cfg = Config::load(&mut *disk.lock().await)
        .await
        .unwrap_or_else(|_| {
            STORAGE_ERROR.store(true, Ordering::Relaxed);
            Config::default()
        });
    spawner.spawn(led_blink_task(led).unwrap());

    let buttons = Buttons::new(p.BOOTSEL, &display);
    let mut rgb_leds = RgbLeds::new(p.PIN_6, &mut display);
    rgb_leds.set_brightness_all(cfg.demo.rgb_brightness);

    // startup jingle, advanced by `Robot::poll` in the menu
    let mut buzzer = Buzzer::new(p.PWM_SLICE3, p.PIN_7);
    if cfg.demo.sound {
        buzzer.play_in_background("!T240 L8 V1 ceg>c");
    }

    // Calibrate the bump sensors while the bumpers are not pressed
    let IrSensors {
        line: line_sensors,
        bump: mut bump_sensors,
    } = IrSensors::new(
        p.PIO1, p.PIN_16, p.PIN_17, p.PIN_18, p.PIN_19, p.PIN_20, p.PIN_21, p.PIN_22, p.PIN_23,
    );
    bump_sensors.calibrate().await;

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

    let mut robot = Robot::new(
        display,
        buttons,
        buzzer,
        motors,
        encoders,
        battery,
        rgb_leds,
        line_sensors,
        bump_sensors,
        cfg,
    );
    menu::run(&mut robot).await
}
