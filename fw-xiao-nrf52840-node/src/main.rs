#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_nrf::pac;
use embassy_nrf::pac::power::regs::Resetreas;
use embassy_time::Timer;

use panic_halt as _;

/// `GPREGRET` value that makes the bootloader start in BLE OTA (DFU) mode
const BOOTLOADER_OTA: u8 = 0xA8;

// Test only: later versions will use either an external button or radio to trigger OTA mode. The reset button will get it's functionality back.
/// Restarts into the bootloader's BLE OTA mode if the reset button was pressed once.
/// A double tap still goes to the UF2 drive: the bootloader handles it before we run.
fn ota_on_reset_button() {
    // Reset reasons add up until cleared (writing 1 clears a bit)
    let reason = pac::POWER.resetreas().read();
    pac::POWER.resetreas().write_value(reason);

    // Only the reset pin. A restart by the bootloader (e.g. after UF2 flashing) also sets
    // SREQ, a power-on sets nothing
    let mut button_only = Resetreas(0);
    button_only.set_resetpin(true);
    if reason.0 == button_only.0 {
        pac::POWER
            .gpregret()
            .write(|w| w.set_gpregret(BOOTLOADER_OTA));
        cortex_m::peripheral::SCB::sys_reset();
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    ota_on_reset_button();
    let p = embassy_nrf::init(Default::default());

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
