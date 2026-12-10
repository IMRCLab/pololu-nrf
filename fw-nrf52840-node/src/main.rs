#![no_std]
#![no_main]

mod csma;
mod frame;
mod radio;
mod traffic;
mod usb;

use embassy_executor::Spawner;
use embassy_nrf::config::HfclkSource;
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_time::Timer;

use panic_halt as _;

#[embassy_executor::task]
async fn led_blink_task(mut led: Output<'static>) {
    loop {
        led.toggle();
        Timer::after_millis(500).await;
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let mut config = embassy_nrf::config::Config::default();

    // USB and the radio need the external 32 MHz crystal
    config.hfclk_source = HfclkSource::ExternalXtal;

    let p = embassy_nrf::init(config);

    let led = Output::new(p.P0_12, Level::High, OutputDrive::Standard); // blue led
    spawner.spawn(led_blink_task(led).unwrap());

    let node = radio::Node::new(p.RADIO, p.RNG);
    usb::init(spawner, p.USBD, node.address());
    spawner.spawn(traffic::task(node).unwrap());
}
