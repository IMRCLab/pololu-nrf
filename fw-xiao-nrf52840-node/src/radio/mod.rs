//! IEEE 802.15.4 node on the nRF52840 radio.
//! For now: broadcast and unicast with a single channel check (no backoff, no retries,
//! no ACKs) and receive.

mod frame;

use embassy_nrf::radio::ieee802154::{Packet, Radio};
use embassy_nrf::{Peri, bind_interrupts, pac, peripherals};
use embassy_time::{Instant, with_deadline};

pub use frame::BROADCAST;
use frame::PayloadTooLong;

bind_interrupts!(struct Irqs {
    RADIO => embassy_nrf::radio::InterruptHandler<peripherals::RADIO>;
});

/// 802.15.4 channel to use (11..=26)
const CHANNEL: u8 = 25;

/// A frame addressed to us (unicast) or to everyone (broadcast)
pub struct Received {
    pub src: u16,
    /// Our address or `BROADCAST`
    pub dst: u16,
    /// Link quality (signal strength) of the frame
    pub lqi: u8,
    packet: Packet,
    payload_start: usize,
}

impl Received {
    pub fn payload(&self) -> &[u8] {
        &self.packet[self.payload_start..]
    }
}

pub struct Node {
    radio: Radio<'static>,
    /// Our short address
    address: u16,
    /// MAC sequence number, +1 per frame sent
    seq: u8,
}

impl Node {
    /// Requires the HFCLK to run from the external crystal (see `main`).
    pub fn new(radio: Peri<'static, peripherals::RADIO>) -> Self {
        let mut radio = Radio::new(radio, Irqs);
        radio.set_channel(CHANNEL);
        // Carrier-sense CCA: embassy's `set_cca(CarrierSense)` zeroes the correlator
        // settings, which disables carrier detection (CCA always reports "clear").
        // Restore them (Nordic 802.15.4 driver defaults)
        pac::RADIO.ccactrl().modify(|w| {
            w.set_ccacorrthres(45); // how well a signal must match 802.15.4 to count
            w.set_ccacorrcnt(2); // this many matches = channel busy
        });

        // Short address: low 16 bits of the chip's random factory ID (not guaranteed unique)
        let id = pac::FICR.deviceid(0).read() as u16;
        let address = if id == BROADCAST { 0xFFFE } else { id };

        Self {
            radio,
            address,
            seq: 0,
        }
    }

    pub fn address(&self) -> u16 {
        self.address
    }

    /// Sends `payload` to every node if the channel is clear.
    /// `Ok(false)` = the channel was busy, nothing was sent.
    pub async fn broadcast(&mut self, payload: &[u8]) -> Result<bool, PayloadTooLong> {
        self.unicast(BROADCAST, payload).await
    }

    /// Sends `payload` to node `dst` if the channel is clear.
    /// `Ok(false)` = the channel was busy, nothing was sent.
    pub async fn unicast(&mut self, dst: u16, payload: &[u8]) -> Result<bool, PayloadTooLong> {
        let mut packet = Packet::new();
        frame::write_data(&mut packet, self.seq, self.address, dst, payload)?;
        self.seq = self.seq.wrapping_add(1);
        Ok(self.radio.try_send(&mut packet).await.is_ok())
    }

    /// Waits for the next frame for us (or broadcast) until `deadline`. `None` = deadline
    /// passed. Skips corrupted frames (CRC), frames of other networks and frames for other
    /// nodes. A frame still arriving at the deadline is lost.
    pub async fn receive(&mut self, deadline: Instant) -> Option<Received> {
        loop {
            let mut packet = Packet::new();
            match with_deadline(deadline, self.radio.receive(&mut packet)).await {
                Err(_) => return None,  // deadline passed
                Ok(Err(_)) => continue, // CRC failed
                Ok(Ok(())) => {}
            }
            let Some(data) = frame::read_data(&packet) else {
                continue;
            };
            if data.dst == self.address || data.dst == BROADCAST {
                return Some(Received {
                    src: data.src,
                    dst: data.dst,
                    lqi: packet.lqi(),
                    packet,
                    payload_start: data.payload_start,
                });
            }
        }
    }
}
