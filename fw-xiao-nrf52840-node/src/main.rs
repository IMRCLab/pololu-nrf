#![no_std]
#![no_main]

use core::cell::Cell;

use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_nrf::config::HfclkSource;
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_nrf::pac;
use embassy_nrf::pac::power::regs::Resetreas;
use embassy_time::{Duration, Ticker, Timer};

use panic_halt as _;

mod storage;

use storage::flash_disk::FlashDisk;
use storage::logger::Logger;
use storage::{layout, usb_msc};

/// `GPREGRET` value that makes the bootloader start in BLE OTA (DFU) mode
const BOOTLOADER_OTA: u8 = 0xA8;

/// A PC that is connected at boot sets up the USB device within this time:
/// then the board is a USB drive (drive mode), otherwise it logs (logging mode)
const ENUMERATION_TIMEOUT: Duration = Duration::from_secs(2);

/// How often the logger writes its data to flash: switching off loses at most
/// this much of the log
const LOG_FLUSH: Duration = Duration::from_millis(500);

/// Period of the example `heartbeat` log event
const HEARTBEAT_PERIOD: Duration = Duration::from_millis(100);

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

/// RGB user LED, active low (High = off): red, green, blue
type Leds = [Output<'static>; 3];
const RED: usize = 0;
const BLUE: usize = 2;

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    ota_on_reset_button();
    let mut config = embassy_nrf::config::Config::default();
    // USB needs the crystal
    config.hfclk_source = HfclkSource::ExternalXtal;
    let p = embassy_nrf::init(config);

    let mut leds: Leds = [
        Output::new(p.P0_26, Level::High, OutputDrive::Standard),
        Output::new(p.P0_30, Level::High, OutputDrive::Standard),
        Output::new(p.P0_06, Level::High, OutputDrive::Standard),
    ];

    let disk = FlashDisk::new(p.QSPI, p.P0_21, p.P0_25, p.P0_20, p.P0_24, p.P0_22, p.P0_23).await;
    let Ok(mut disk) = disk else {
        // No flash: no drive, no log
        blink(leds, &Cell::new(true)).await
    };

    // Only the firmware formats the drive (fixed layout for the log). Takes
    // well under a second, with the LED white.
    let mut storage_ok = true;
    if !layout::is_valid(&mut disk).await {
        leds.iter_mut().for_each(|led| led.set_low());
        storage_ok = layout::format(&mut disk).await.is_ok();
        leds.iter_mut().for_each(|led| led.set_high());
    }
    let disk = usb_msc::init(spawner, p.USBD, disk);

    // The mode is chosen once at boot: a connected PC sets up the USB device
    // within a few hundred milliseconds. Changing the mode takes a reset.
    if usb_msc::wait_configured(ENUMERATION_TIMEOUT).await {
        // Drive mode: the PC owns the drive, the board does nothing else
        // (LED blue; red blinking fast too if the drive couldn't be formatted)
        usb_msc::enable_drive();
        leds[BLUE].set_low();
        loop {
            if !storage_ok {
                leds[RED].toggle();
            }
            Timer::after_millis(100).await;
        }
    }

    // Logging mode: the firmware owns the drive. A PC plugged in later sees
    // the drive without a medium. Held for good: USB doesn't use the drive.
    let mut disk = disk.lock().await;
    // Erases what the previous run logged: ~8 ms per 64 KiB it wrote
    let mut logger = match storage_ok {
        true => Logger::start(&mut disk, LOG_FLUSH).await.ok(),
        false => None,
    };
    let storage_error = Cell::new(logger.is_none());

    match select(
        blink(leds, &storage_error),
        log(&mut logger, &storage_error),
    )
    .await
    {
        Either::First(never) | Either::Second(never) => never,
    }
}

/// Logs the example `heartbeat` event. Stops logging after a write error or
/// when the log is full.
async fn log(logger: &mut Option<Logger<'_>>, storage_error: &Cell<bool>) -> ! {
    let mut ticker = Ticker::every(HEARTBEAT_PERIOD);
    let mut count: u32 = 0;
    loop {
        ticker.next().await;
        let Some(log) = logger else { continue };
        if log.heartbeat(count).await.is_err() {
            *logger = None;
            storage_error.set(true);
        }
        count = count.wrapping_add(1);
    }
}

/// Red, green, blue, 500 ms each; red blinking fast after a storage error
/// (flash, drive, log)
async fn blink(mut leds: Leds, storage_error: &Cell<bool>) -> ! {
    loop {
        if storage_error.get() {
            leds[RED].toggle();
            Timer::after_millis(100).await;
            continue;
        }
        for led in &mut leds {
            led.set_low();
            Timer::after_millis(500).await;
            led.set_high();
        }
    }
}
