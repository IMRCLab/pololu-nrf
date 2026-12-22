#![no_std]
#![no_main]

mod radio;
mod traffic;
mod usb;

use embassy_executor::Spawner;
use embassy_nrf::config::HfclkSource;
#[cfg(feature = "ota-button")]
use embassy_nrf::gpio::{Input, Pull};
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_nrf::pac;
#[cfg(not(feature = "ota-button"))]
use embassy_nrf::pac::power::regs::Resetreas;
use embassy_time::Timer;

use panic_halt as _;

/// `GPREGRET` value that makes the bootloader start in BLE OTA (DFU) mode
const BOOTLOADER_OTA: u8 = 0xA8;

/// Restarts into the bootloader's BLE OTA mode
fn restart_into_ota() -> ! {
    pac::POWER
        .gpregret()
        .write(|w| w.set_gpregret(BOOTLOADER_OTA));
    cortex_m::peripheral::SCB::sys_reset()
}

/// Restarts into BLE OTA mode when the button on D0 is pressed (D0 to GND).
/// Without a button the pull-up keeps D0 high and nothing happens.
#[cfg(feature = "ota-button")]
#[embassy_executor::task]
async fn ota_button_task(mut button: Input<'static>) {
    loop {
        button.wait_for_low().await;
        // Debounce: only a press still held after 50 ms counts
        Timer::after_millis(50).await;
        if button.is_low() {
            restart_into_ota();
        }
    }
}

// Without the `ota-button` feature, the reset button triggers OTA mode instead.
/// Restarts into the bootloader's BLE OTA mode if the reset button was pressed once.
/// A double tap still goes to the UF2 drive: the bootloader handles it before we run.
#[cfg(not(feature = "ota-button"))]
fn ota_on_reset_button() {
    // Reset reasons add up until cleared (writing 1 clears a bit)
    let reason = pac::POWER.resetreas().read();
    pac::POWER.resetreas().write_value(reason);

    // Only the reset pin. A restart by the bootloader (e.g. after UF2 flashing) also sets
    // SREQ, a power-on sets nothing
    let mut button_only = Resetreas(0);
    button_only.set_resetpin(true);
    if reason.0 == button_only.0 {
        restart_into_ota();
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    #[cfg(not(feature = "ota-button"))]
    ota_on_reset_button();

    let mut config = embassy_nrf::config::Config::default();
    // USB and the radio need the external 32 MHz crystal
    config.hfclk_source = HfclkSource::ExternalXtal;
    let p = embassy_nrf::init(config);

    // D0 = P0.02
    #[cfg(feature = "ota-button")]
    spawner.spawn(ota_button_task(Input::new(p.P0_02, Pull::Up)).unwrap());

    let node = radio::Node::new(p.RADIO, p.RNG);
    usb::init(spawner, p.USBD, node.address());
    spawner.spawn(traffic::task(node).unwrap());

    // RGB user LED, active low (High = off)
    let mut leds = [
        Output::new(p.P0_26, Level::High, OutputDrive::Standard), // red
        Output::new(p.P0_30, Level::High, OutputDrive::Standard), // green
        Output::new(p.P0_06, Level::High, OutputDrive::Standard), // blue
    ];

    // Red, green, blue, 500 ms each
    loop {
        for led in &mut leds {
            led.set_low();
            Timer::after_millis(500).await;
            led.set_high();
        }
    }
}
