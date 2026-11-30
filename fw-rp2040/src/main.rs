#![no_std]
#![no_main]

mod display;

use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::gpio::{Level, Output};
use embassy_time::{Duration, Ticker, Timer};
use embassy_rp::peripherals::DMA_CH0;
use embassy_time::{Duration, Timer};
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::BinaryColor,
    prelude::*,
    text::{Baseline, Text},
};

use embassy_rp::pwm::{Config as PwmConfig, Pwm};
use panic_halt as _;

mod board {
    pub mod encoder;
    pub mod motor;
}
use crate::board::{encoder, motor::init_motors};
use display::Display;

bind_interrupts!(struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

#[embassy_executor::task]
async fn led_blink_task(mut led: Output<'static>) {
    loop {
        led.toggle();
        Timer::after(Duration::from_millis(500)).await;
    }
}

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let p = embassy_rp::init(Default::default());

     // Yellow LED, active low.
    let led = Output::new(p.PIN_25, Level::High);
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
  
    let _encoders = encoder::Encoders::new(p.PIO0, p.PIN_12, p.PIN_13, p.PIN_8, p.PIN_9);
    let _ = _encoders.counts();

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

    // test spin (no encoder readings used yet)
    let mut ticker = Ticker::every(Duration::from_millis(1));
    let mut speed: f32 = 0.0;
    let mut delta: f32 = 0.0001;
    let max_duty = 0.3;
    loop {
        ticker.next().await;
        speed += delta;
        if speed.abs() >= max_duty {
            delta *= -1.0;
        }
        motors.set_speed(speed, -speed);
    }

    // Never return: dropping `display` would release its pins and blank the screen.
    core::future::pending::<()>().await;
}
