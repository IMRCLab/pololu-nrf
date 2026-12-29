//! USB serial (CDC-ACM) port: prints the ToF distances as text.

use core::fmt::Write;

use embassy_executor::Spawner;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_nrf::{Peri, bind_interrupts, peripherals};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, UsbDevice};
use static_cell::StaticCell;

use crate::tof::{Grid, SIDE};

bind_interrupts!(struct Irqs {
    USBD => embassy_nrf::usb::InterruptHandler<peripherals::USBD>;
    CLOCK_POWER => embassy_nrf::usb::vbus_detect::InterruptHandler;
});

type UsbDriver = Driver<'static, HardwareVbusDetect>;

/// Largest USB full-speed bulk packet
const MAX_PACKET: usize = 64;

/// The grid to print next. A newer one replaces it if the PC is too slow
pub static GRID: Signal<CriticalSectionRawMutex, Grid> = Signal::new();

/// Sets up the USB device and spawns its tasks
pub fn init(spawner: Spawner, usbd: Peri<'static, peripherals::USBD>) {
    let driver = Driver::new(usbd, Irqs, HardwareVbusDetect::new(Irqs));

    // 0x1209:0x0001 is the pid.codes test ID
    let mut config = embassy_usb::Config::new(0x1209, 0x0001);
    config.manufacturer = Some("IMRCLab");
    config.product = Some("XIAO nRF52840 node");
    config.max_power = 250; // current draw in mA, the ToF sensor alone peaks at 150

    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    static CDC_STATE: StaticCell<State> = StaticCell::new();

    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 256]),
        &mut [], // no Microsoft OS descriptors
        CONTROL_BUF.init([0; 64]),
    );

    // Shows up as /dev/ttyACM* on Linux
    let class = CdcAcmClass::new(
        &mut builder,
        CDC_STATE.init(State::new()),
        MAX_PACKET as u16,
    );

    spawner.spawn(usb_task(builder.build()).unwrap());
    spawner.spawn(print_task(class).unwrap());
}

/// Runs the USB stack (enumeration, control requests). Must run forever.
#[embassy_executor::task]
async fn usb_task(mut device: UsbDevice<'static, UsbDriver>) -> ! {
    device.run().await
}

#[embassy_executor::task]
async fn print_task(mut class: CdcAcmClass<'static, UsbDriver>) {
    loop {
        class.wait_connection().await;
        let _ = print_grids(&mut class).await; // returns when the PC disconnects
    }
}

/// Prints every grid from `GRID`: one line per row with the distances in mm (`-` = not
/// valid), then an empty line
async fn print_grids(class: &mut CdcAcmClass<'static, UsbDriver>) -> Result<(), EndpointError> {
    loop {
        let grid = GRID.wait().await;
        for row in grid.chunks(SIDE) {
            let mut line = Line::new();
            // Always fits: up to 8 zones with 6 characters at most, and the line end
            for zone in row {
                let _ = match zone {
                    Some(mm) => write!(line, "{mm:>5}"),
                    None => write!(line, "    -"),
                };
            }
            let _ = write!(line, "\r\n");
            class.write_packet(line.as_bytes()).await?;
        }
        class.write_packet(b"\r\n").await?;
    }
}

/// Text buffer for one USB packet
struct Line {
    buf: [u8; MAX_PACKET],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Self {
            buf: [0; MAX_PACKET],
            len: 0,
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let dst = self.buf.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        dst.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}
