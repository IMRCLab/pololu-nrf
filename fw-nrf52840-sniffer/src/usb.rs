//! USB serial (CDC-ACM) port

use embassy_executor::Spawner;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_nrf::{Peri, bind_interrupts, peripherals};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, UsbDevice};
use static_cell::StaticCell;

use core::fmt::Write;
use core::sync::atomic::Ordering;
use embassy_nrf::radio::ieee802154::Packet;

use crate::frame::{self, Kind};
use crate::radio::{DROPPED, FRAMES};

bind_interrupts!(struct Irqs {
    USBD => embassy_nrf::usb::InterruptHandler<peripherals::USBD>;
    CLOCK_POWER => embassy_nrf::usb::vbus_detect::InterruptHandler;
});

type UsbDriver = Driver<'static, HardwareVbusDetect>;

/// Largest USB full-speed bulk packet
const MAX_PACKET: u16 = 64;

/// Sets up the USB device and spawns its tasks.
pub fn init(spawner: Spawner, usbd: Peri<'static, peripherals::USBD>) {
    let driver = Driver::new(usbd, Irqs, HardwareVbusDetect::new(Irqs));

    // 0x1209:0x0001 is the pid.codes test ID
    let mut config = embassy_usb::Config::new(0x1209, 0x0001);
    config.manufacturer = Some("IMRCLab");
    config.product = Some("nRF52840 sniffer");
    config.serial_number = Some("0001");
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

/// Sends every frame from `FRAMES` as one text line:
/// `DATA lqi=187 seq=12 dst=0x91e0 src=0x3a7c ackreq payload=0c000000` (our data frames,
/// `ackreq` = the sender waits for an ACK), `ACK lqi=187 seq=12`, and one short notice for
/// foreign frames. `lqi=` only in `rx` builds: sent frames have no LQI.
/// `DROPPED 3` = that many frames were lost since the last line because the queue was full.
async fn forward(class: &mut CdcAcmClass<'static, UsbDriver>) -> Result<(), EndpointError> {
    let mut batch = [0u8; BATCH_LEN];
    loop {
        // Wait for one frame, then add all queued frames whose lines fit
        let mut packet = FRAMES.receive().await;
        let mut len = 0;
        let dropped = DROPPED.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            let mut line = Line::new();
            let _ = write!(line, "DROPPED {dropped}\r\n");
            batch[..line.len].copy_from_slice(line.as_bytes());
            len = line.len;
        }
        loop {
            let mut line = Line::new();
            format_frame(&packet, &mut line);
            batch[len..len + line.len].copy_from_slice(line.as_bytes());
            len += line.len;
            if len + LINE_LEN > BATCH_LEN {
                break;
            }
            match FRAMES.try_receive() {
                Ok(next) => packet = next,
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

fn format_frame(packet: &Packet, line: &mut Line) {
    #[cfg(feature = "rx")]
    let lqi = packet.lqi();
    // Fits by construction (see `LINE_LEN`), so writing can't fail
    let _ = match frame::read(packet) {
        Kind::Data {
            seq,
            dst,
            src,
            ack_request,
            payload,
        } => {
            let _ = line.write_str("DATA ");
            #[cfg(feature = "rx")]
            let _ = write!(line, "lqi={lqi} ");
            let _ = write!(line, "seq={seq} dst=0x{dst:04x} src=0x{src:04x} ");
            if ack_request {
                let _ = line.write_str("ackreq ");
            }
            let _ = line.write_str("payload=");
            for byte in payload {
                let _ = write!(line, "{byte:02x}");
            }
            Ok(())
        }
        Kind::Ack { seq } => {
            let _ = line.write_str("ACK ");
            #[cfg(feature = "rx")]
            let _ = write!(line, "lqi={lqi} ");
            write!(line, "seq={seq}")
        }
        Kind::Foreign { pan: Some(pan) } => write!(line, "frame on PAN 0x{pan:04x} detected"),
        Kind::Foreign { pan: None } => line.write_str("frame without PAN detected"),
    };
    let _ = line.write_str("\r\n");
}

/// Longest line: "DATA lqi=255 seq=255 dst=0xffff src=0xffff ackreq payload=" (58)
/// + 116 payload bytes in hex (232) + "\r\n" (2) = 292.
const LINE_LEN: usize = 292;

/// Bytes sent in one USB transfer (at least one full line). One transfer per line can't keep
/// up with a busy channel (the host polls the port only so often), so all queued lines
/// are packed together: ~13 of the longest lines per transfer.
const BATCH_LEN: usize = 64 * MAX_PACKET as usize;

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
