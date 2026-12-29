#![no_std]
#![no_main]

mod tof;
mod usb;

use core::convert::Infallible;

use embassy_executor::Spawner;
use embassy_nrf::config::HfclkSource;
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_nrf::pac;
use embassy_nrf::pac::power::regs::Resetreas;
use embassy_nrf::spim;
use embassy_time::{Delay, Timer};
use vl53_8x8::{Error, Sensor};

use panic_halt as _;

use tof::{Grid, TofSpi};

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

/// Anything closer than this turns the LED blue
const CLOSE_MM: i16 = 200;

/// Uploads the sensor's firmware, then measures and prints the distances until an error occurs.
/// Blue: something is closer than `CLOSE_MM`, green: nothing is
async fn measure(
    tof: &mut Sensor<TofSpi, Delay>,
    green: &mut Output<'static>,
    blue: &mut Output<'static>,
) -> Result<Infallible, Error<spim::Error>> {
    tof.init().await?; // selects the 4x4 grid
    tof.set_ranging_frequency_hz(10).await?;
    tof.start_ranging().await?;
    loop {
        tof.poll_data_ready().await?;
        let data = tof.get_ranging_data().await?;
        // Status 5 and 9: the distance is valid
        let grid: Grid = core::array::from_fn(|i| {
            matches!(data.target_status[i], 5 | 9).then_some(data.distance_mm[i])
        });
        usb::GRID.signal(grid);

        let close = grid.iter().flatten().any(|&mm| mm < CLOSE_MM);
        blue.set_level((!close).into());
        green.set_level(close.into());
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    ota_on_reset_button();

    let mut config = embassy_nrf::config::Config::default();
    config.hfclk_source = HfclkSource::ExternalXtal; // USB needs the 32 MHz crystal
    let p = embassy_nrf::init(config);

    usb::init(spawner, p.USBD);

    // User LED, active low (High = off)
    let mut red = Output::new(p.P0_26, Level::High, OutputDrive::Standard);
    let mut green = Output::new(p.P0_30, Level::High, OutputDrive::Standard);
    let mut blue = Output::new(p.P0_06, Level::High, OutputDrive::Standard);

    // SCK = D8, MISO = D9, MOSI = D10, CS = D1
    let spi = TofSpi::new(p.SPI2, p.P1_13, p.P1_14, p.P1_15, p.P0_03);
    let mut tof = Sensor::new(spi, Delay);

    // Red: no sensor found, red + green: another error. Then try again
    loop {
        let Err(error) = measure(&mut tof, &mut green, &mut blue).await;
        blue.set_high();
        red.set_low();
        green.set_level(matches!(error, Error::NotAlive).into());
        Timer::after_millis(500).await;
        red.set_high();
        green.set_high();
    }
}
