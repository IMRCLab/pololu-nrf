//! IEEE 802.15.4 node: broadcast, unicast (both with CSMA-CA, no ACKs) and receive.

use core::pin::pin;

use embassy_nrf::mode::Async;
use embassy_nrf::radio::ieee802154::{Packet, Radio};
use embassy_nrf::rng::Rng;
use embassy_nrf::{Peri, bind_interrupts, pac, peripherals};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Instant, with_deadline};

use crate::csma::{self, SendResult};
use crate::frame::{BROADCAST, HEADER_LEN, Header};

bind_interrupts!(struct Irqs {
    RADIO => embassy_nrf::radio::InterruptHandler<peripherals::RADIO>;
    RNG => embassy_nrf::rng::InterruptHandler<peripherals::RNG>;
});

/// 802.15.4 channel to use (11..=26)
const CHANNEL: u8 = 25;

/// Largest payload: what fits into a packet after the header (116 bytes)
pub const MAX_PAYLOAD: usize = Packet::CAPACITY as usize - HEADER_LEN;

/// The payload is longer than `MAX_PAYLOAD`, nothing was sent
pub struct PayloadTooLong;

/// Frames received while sending (during the backoff), kept for `receive`.
/// Full = frame dropped
const HEARD_LEN: usize = 4;

pub struct Node {
    radio: Radio<'static>,
    rng: Rng<'static, Async>,
    address: u16,
    /// MAC sequence number, +1 per frame sent
    seq: u8,
    /// Frames for us received while sending
    heard: Channel<NoopRawMutex, Received, HEARD_LEN>,
}

/// A frame addressed to us (unicast) or to everyone (broadcast)
pub struct Received {
    pub src: u16,
    /// Our address or `BROADCAST`
    pub dst: u16,
    /// Link quality (signal strength) of the frame
    pub lqi: u8,
    packet: Packet,
}

impl Received {
    pub fn payload(&self) -> &[u8] {
        &self.packet[HEADER_LEN..]
    }
}

impl Node {
    /// Requires the HFCLK to run from the external crystal (see `main`).
    pub fn new(
        radio: Peri<'static, peripherals::RADIO>,
        rng: Peri<'static, peripherals::RNG>,
    ) -> Self {
        let mut radio = Radio::new(radio, Irqs);
        radio.set_channel(CHANNEL);
        // Carrier-sense CCA: embassy's `set_cca(CarrierSense)` zeroes the correlator
        // settings, which disables carrier detection (CCA always reports "clear").
        // Restore them (Nordic 802.15.4 driver defaults)
        pac::RADIO.ccactrl().modify(|w| {
            w.set_ccacorrthres(45); // how well a signal must match 802.15.4 to count
            w.set_ccacorrcnt(2); // this many matches = channel busy
        });

        // Short address: low 16 bits of the chip's random factory ID (Factory information configuration registers) (not guaranteed unique)
        // For the course it might be practical to have a lookup table for each robot
        let id = pac::FICR.deviceid(0).read() as u16;
        let address = if id == BROADCAST { 0xFFFE } else { id };

        Self {
            radio,
            rng: Rng::new(rng, Irqs),
            address,
            seq: 0,
            heard: Channel::new(),
        }
    }

    pub fn address(&self) -> u16 {
        self.address
    }

    /// Sends `payload` (at most `MAX_PAYLOAD` bytes) to every node, with CSMA-CA.
    pub async fn broadcast(&mut self, payload: &[u8]) -> Result<SendResult, PayloadTooLong> {
        self.unicast(BROADCAST, payload).await
    }

    /// Sends `payload` (at most `MAX_PAYLOAD` bytes) to node `dst`, with CSMA-CA.
    pub async fn unicast(
        &mut self,
        dst: u16,
        payload: &[u8],
    ) -> Result<SendResult, PayloadTooLong> {
        if payload.len() > MAX_PAYLOAD {
            return Err(PayloadTooLong);
        }
        let header = Header {
            seq: self.seq,
            dst,
            src: self.address,
        }
        .to_bytes();
        self.seq = self.seq.wrapping_add(1);

        let mut packet = Packet::new();
        packet.set_len((HEADER_LEN + payload.len()) as u8);
        packet[..HEADER_LEN].copy_from_slice(&header);
        packet[HEADER_LEN..].copy_from_slice(payload);
        let (address, heard) = (self.address, &self.heard);
        let result = csma::send(&mut self.radio, &mut self.rng, &mut packet, |rx| {
            if let Some(frame) = accept(rx, address) {
                let _ = heard.try_send(frame);
            }
        });
        Ok(result.await)
    }

    /// Returns the next frame for us (or broadcast): first those received while sending,
    /// then waits for a new one until `deadline` (`Instant::MAX`: forever). `None` = no frame.
    /// A frame still arriving at the deadline is received completely first.
    /// Skips corrupted frames (CRC), frames of other networks and frames for other nodes.
    pub async fn receive(&mut self, deadline: Instant) -> Option<Received> {
        if let Ok(frame) = self.heard.try_receive() {
            return Some(frame);
        }
        while Instant::now() < deadline {
            let packet = listen_until(&mut self.radio, deadline).await;
            if let Some(frame) = packet.and_then(|p| accept(p, self.address)) {
                return Some(frame);
            }
        }
        None
    }
}

/// Receives one frame until `deadline`. `None` = deadline passed or CRC failed.
/// Unlike cancelling `Radio::receive` at the deadline, this doesn't cut off a frame
/// that is just arriving: it is received completely (at most ~4 ms) first.
pub async fn listen_until(radio: &mut Radio<'_>, deadline: Instant) -> Option<Packet> {
    let mut packet = Packet::new();
    // Set when a frame's length field was received (= a frame is arriving).
    // Clear old ones, e.g. from our own sending. Embassy doesn't touch it
    let frame_start = pac::RADIO.events_framestart();
    frame_start.write_value(0);

    let received = {
        let mut receiving = pin!(radio.receive(&mut packet));
        match with_deadline(deadline, &mut receiving).await {
            Ok(result) => result.is_ok(),
            Err(_) if frame_start.read() != 0 => receiving.await.is_ok(),
            Err(_) => return None,
        }
    };
    received.then_some(packet)
}

/// `packet` as `Received` if it is one of our frames, addressed to `me` or broadcast
fn accept(packet: Packet, me: u16) -> Option<Received> {
    let (header, _) = Header::parse(&packet)?;
    if header.dst != me && header.dst != BROADCAST {
        return None;
    }
    Some(Received {
        src: header.src,
        dst: header.dst,
        lqi: packet.lqi(),
        packet,
    })
}
