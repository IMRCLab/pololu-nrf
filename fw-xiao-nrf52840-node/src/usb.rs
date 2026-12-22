//! USB serial (CDC-ACM) port: one text line per radio event, for logging on the PC
//! (`tools/nrf-comm/log.py`).

use core::fmt::Write;

use embassy_executor::Spawner;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_nrf::{Peri, bind_interrupts, peripherals};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, UsbDevice};
use static_cell::StaticCell;

use crate::radio::BROADCAST;

bind_interrupts!(struct Irqs {
    USBD => embassy_nrf::usb::InterruptHandler<peripherals::USBD>;
    CLOCK_POWER => embassy_nrf::usb::vbus_detect::InterruptHandler;
});

type UsbDriver = Driver<'static, HardwareVbusDetect>;

/// Largest USB full-speed bulk packet
const MAX_PACKET: u16 = 64;

pub enum Event {
    /// We sent test frame `n` (`sent`) or dropped it because the channel stayed busy,
    /// after `attempts` channel checks. Unicast only: it went on air `tries` times,
    /// `acked` = the ACK came back
    Tx {
        src: u16,
        dst: u16,
        n: u32,
        attempts: u8,
        sent: bool,
        tries: u8,
        acked: bool,
    },
    /// We received test frame `n`
    Rx { src: u16, dst: u16, n: u32, lqi: u8 },
}

/// Events to send to the PC. Full (e.g. no PC connected) = event dropped
pub static EVENTS: Channel<CriticalSectionRawMutex, Event, 16> = Channel::new();

/// Sets up the USB device and spawns its tasks. The serial number is the node `address`
/// in hex, so each node gets its own `/dev/serial/by-id/` name.
pub fn init(spawner: Spawner, usbd: Peri<'static, peripherals::USBD>, address: u16) {
    let driver = Driver::new(usbd, Irqs, HardwareVbusDetect::new(Irqs));

    static SERIAL: StaticCell<Line> = StaticCell::new();
    let serial = SERIAL.init(Line::new());
    let _ = write!(serial, "{address:04x}");

    // 0x1209:0x0001 is the pid.codes test ID
    let mut config = embassy_usb::Config::new(0x1209, 0x0001);
    config.manufacturer = Some("IMRCLab");
    config.product = Some("XIAO nRF52840 node");
    config.serial_number = Some(serial.as_str());
    config.max_power = 100; // current draw in mA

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

    // One CDC-ACM (USB serial) port, shows up as /dev/ttyACM* on Linux
    let class = CdcAcmClass::new(&mut builder, CDC_STATE.init(State::new()), MAX_PACKET);

    spawner.spawn(usb_task(builder.build()).unwrap());
    spawner.spawn(forward_task(class).unwrap());
}

/// Runs the USB stack (enumeration, control requests). Must run forever.
#[embassy_executor::task]
async fn usb_task(mut device: UsbDevice<'static, UsbDriver>) -> ! {
    device.run().await
}

#[embassy_executor::task]
async fn forward_task(mut class: CdcAcmClass<'static, UsbDriver>) {
    loop {
        class.wait_connection().await;
        let _ = forward(&mut class).await; // returns when the PC disconnects
    }
}

/// Sends every event from `EVENTS` as one line:
/// `TX src=0x3a7c dst=0xffff n=12 attempts=1 sent` (or `busy`),
/// `TX src=0x3a7c dst=0x91e0 n=13 attempts=2 sent tries=2 acked` (unicast, or `noack`),
/// `RX src=0x3a7c dst=0xffff n=12 lqi=187`.
async fn forward(class: &mut CdcAcmClass<'static, UsbDriver>) -> Result<(), EndpointError> {
    loop {
        let event = EVENTS.receive().await;
        let mut line = Line::new();
        // Fits by construction (see `LINE_LEN`), so writing can't fail
        let _ = match event {
            Event::Tx {
                src,
                dst,
                n,
                attempts,
                sent,
                tries,
                acked,
            } => {
                let result = if sent { "sent" } else { "busy" };
                let _ = write!(
                    line,
                    "TX src=0x{src:04x} dst=0x{dst:04x} n={n} attempts={attempts} {result}"
                );
                if sent && dst != BROADCAST {
                    let acked = if acked { "acked" } else { "noack" };
                    let _ = write!(line, " tries={tries} {acked}");
                }
                write!(line, "\r\n")
            }
            Event::Rx { src, dst, n, lqi } => write!(
                line,
                "RX src=0x{src:04x} dst=0x{dst:04x} n={n} lqi={lqi}\r\n"
            ),
        };
        // Longer lines are split across packets, the PC joins them again
        let bytes = line.as_str().as_bytes();
        for chunk in bytes.chunks(MAX_PACKET as usize) {
            class.write_packet(chunk).await?;
        }
        // A full last packet means "more data follows": an empty packet ends the transfer
        if bytes.len().is_multiple_of(MAX_PACKET as usize) {
            class.write_packet(&[]).await?;
        }
    }
}

/// Longest line: "TX src=0xffff dst=0xfffe n=4294967295 attempts=255 sent tries=255 noack\r\n"
/// (73 bytes)
const LINE_LEN: usize = 80;

/// Fixed-size text buffer
struct Line {
    buf: [u8; LINE_LEN],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Self {
            buf: [0; LINE_LEN],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        // Only `write_str` fills the buffer, so it is always valid UTF-8
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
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
