//! USB serial (CDC-ACM) port: one text line per radio event.

use core::fmt::Write;

use embassy_executor::Spawner;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_nrf::{Peri, bind_interrupts, peripherals};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, UsbDevice};
use static_cell::StaticCell;

use crate::traffic::{EVENTS, Event};

bind_interrupts!(struct Irqs {
    USBD => embassy_nrf::usb::InterruptHandler<peripherals::USBD>;
    CLOCK_POWER => embassy_nrf::usb::vbus_detect::InterruptHandler;
});

type UsbDriver = Driver<'static, HardwareVbusDetect>;

/// Largest USB full-speed bulk packet
const MAX_PACKET: u16 = 64;

/// Sets up the USB device and spawns its tasks. The serial number is the node `address`
/// in hex, so each dongle gets its own `/dev/serial/by-id/` name.
pub fn init(spawner: Spawner, usbd: Peri<'static, peripherals::USBD>, address: u16) {
    let driver = Driver::new(usbd, Irqs, HardwareVbusDetect::new(Irqs));

    static SERIAL: StaticCell<Line> = StaticCell::new();
    let serial = SERIAL.init(Line::new());
    let _ = write!(serial, "{address:04x}");

    // 0x1209:0x0001 is the pid.codes test ID
    let mut config = embassy_usb::Config::new(0x1209, 0x0001);
    config.manufacturer = Some("IMRCLab");
    config.product = Some("nRF52840 node");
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
        let _ = forward(&mut class).await; // returns when the host disconnects
    }
}

/// Bytes sent in one USB transfer. One packet per line only gets ~270 lines/s
/// to the host, so all queued lines are packed together.
const BATCH_LEN: usize = 4 * MAX_PACKET as usize;

/// Sends every event from `EVENTS` as one text line:
/// `TX src=0x3a7c dst=0xffff n=12 attempts=1 sent` (or `busy` if dropped),
/// `RX src=0x3a7c dst=0xffff n=12 lqi=187`.
async fn forward(class: &mut CdcAcmClass<'static, UsbDriver>) -> Result<(), EndpointError> {
    let mut batch = [0u8; BATCH_LEN];
    loop {
        // Wait for one event, then add all queued events that fit
        let mut event = EVENTS.receive().await;
        let mut len = 0;
        loop {
            let mut line = Line::new();
            format_event(&event, &mut line);
            batch[len..len + line.len].copy_from_slice(&line.buf[..line.len]);
            len += line.len;
            if len + LINE_LEN > BATCH_LEN {
                break;
            }
            match EVENTS.try_receive() {
                Ok(next) => event = next,
                Err(_) => break,
            }
        }

        // Lines may be split across packets, the host joins them again
        for chunk in batch[..len].chunks(MAX_PACKET as usize) {
            class.write_packet(chunk).await?;
        }
        // A full last packet means "more data follows": an empty packet ends the transfer
        if len.is_multiple_of(MAX_PACKET as usize) {
            class.write_packet(&[]).await?;
        }
    }
}

fn format_event(event: &Event, line: &mut Line) {
    // Fits by construction (see `Line`), so writing can't fail
    let _ = match event {
        Event::Tx {
            src,
            dst,
            n,
            result,
        } => write!(
            line,
            "TX src=0x{src:04x} dst=0x{dst:04x} n={n} attempts={} {}\r\n",
            result.attempts,
            if result.sent { "sent" } else { "busy" }
        ),
        Event::Rx { src, dst, n, lqi } => write!(
            line,
            "RX src=0x{src:04x} dst=0x{dst:04x} n={n} lqi={lqi}\r\n"
        ),
    };
}

/// Longest line: "TX src=0xffff dst=0xffff n=4294967295 attempts=5 busy\r\n" (55)
const LINE_LEN: usize = 64;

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
