#![no_std]
#![no_main]

use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::flash::Flash;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::DMA_CH0;
use embassy_rp::pwm::{Config as PwmConfig, Pwm};
use embassy_time::{Duration, Timer};
use panic_halt as _;

mod board {
    pub mod battery;
    pub mod buttons;
    pub mod buzzer;
    pub mod display;
    pub mod encoder;
    pub mod motor;
    pub mod rgb_leds;
    pub mod yellow_led;
}
/// USB drive in flash
mod storage {
    pub mod flash_disk;
    pub mod usb_msc;
}
mod demos;
mod menu;
mod robot;
mod ui;

use crate::board::{
    battery::Battery, buttons::Buttons, buzzer::Buzzer, display::Display, encoder,
    motor::init_motors, rgb_leds::RgbLeds, yellow_led::YellowLed,
};
use crate::robot::Robot;
use crate::storage::{flash_disk::FlashDisk, usb_msc};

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

    let buttons = Buttons::new(p.BOOTSEL, &display);
    let mut rgb_leds = RgbLeds::new(p.PIN_6, &mut display);
    rgb_leds.set_brightness_all(4);

    // startup jingle, advanced by `Robot::poll` in the menu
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

    let mut robot = Robot::new(
        display, buttons, buzzer, motors, encoders, battery, rgb_leds,
    );
    menu::run(&mut robot).await
}
