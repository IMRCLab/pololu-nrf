#![no_std]
#![no_main]

mod tof;
mod usb;

use embassy_executor::Spawner;
use embassy_nrf::config::HfclkSource;
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_nrf::pac;
use embassy_nrf::pac::power::regs::Resetreas;

use panic_halt as _;

use tof::TofSpi;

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
async fn main(spawner: Spawner) {
    ota_on_reset_button();

    let mut config = embassy_nrf::config::Config::default();
    config.hfclk_source = HfclkSource::ExternalXtal; // USB needs the 32 MHz crystal
    let p = embassy_nrf::init(config);

    usb::init(spawner, p.USBD);

    // SCK = D8, MISO = D9, MOSI = D10, CS = D1
    let spi = TofSpi::new(p.SPI2, p.P1_13, p.P1_14, p.P1_15, p.P0_03);
    // User LED, active low (High = off)
    let red = Output::new(p.P0_26, Level::High, OutputDrive::Standard);
    let green = Output::new(p.P0_30, Level::High, OutputDrive::Standard);
    let blue = Output::new(p.P0_06, Level::High, OutputDrive::Standard);
    spawner.spawn(tof::task(spi, red, green, blue).unwrap());
}
