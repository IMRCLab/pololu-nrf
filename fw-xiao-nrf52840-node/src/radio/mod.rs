//! IEEE 802.15.4 node on the nRF52840 radio.
//! Broadcast and unicast with unslotted CSMA-CA (802.15.4 style): wait a random backoff,
//! check the channel (CCA), send if clear, otherwise back off longer and try again.
//! Unicast frames ask for an ACK; the sender waits `ACK_WAIT` for it (no resend yet).
//! Received unicast frames are ACKed. The radio doesn't listen during the backoff.

mod frame;

use embassy_nrf::mode::Async;
use embassy_nrf::radio::ieee802154::{Packet, Radio};
use embassy_nrf::rng::Rng;
use embassy_nrf::{Peri, bind_interrupts, pac, peripherals};
use embassy_time::{Duration, Instant, Timer, with_deadline};

pub use frame::BROADCAST;
use frame::PayloadTooLong;

bind_interrupts!(struct Irqs {
    RADIO => embassy_nrf::radio::InterruptHandler<peripherals::RADIO>;
    RNG => embassy_nrf::rng::InterruptHandler<peripherals::RNG>;
});

/// 802.15.4 channel to use (11..=26)
const CHANNEL: u8 = 25;

/// One backoff period: 20 symbols of 16 µs (802.15.4 default `aUnitBackoffPeriod`), 320 µs
const UNIT: Duration = Duration::from_micros(320);
/// Backoff exponent of the first attempt: wait 0..2^3-1 units
const MIN_BE: u8 = 3;
/// Largest backoff exponent: wait at most 2^5-1 units
const MAX_BE: u8 = 5;
/// Retries after the first busy channel (802.15.4 default `macMaxCSMABackoffs`)
const MAX_RETRIES: u8 = 4;

/// How long to wait for an ACK after sending. The standard waits 864 µs, our ACKs are
/// sent by software (with a CCA), so they take a bit longer
const ACK_WAIT: Duration = Duration::from_millis(2);

pub struct SendResult {
    /// `false` = the channel was busy every time, the frame was not sent
    pub sent: bool,
    /// Number of channel checks (CCA), 1 = sent or given up on the first try
    pub attempts: u8,
    /// Unicast: the ACK came back. Always `false` for broadcast
    pub acked: bool,
}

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
    /// Random backoff times
    rng: Rng<'static, Async>,
    /// Our short address
    address: u16,
    /// MAC sequence number, +1 per frame sent
    seq: u8,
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

        // Short address: low 16 bits of the chip's random factory ID (not guaranteed unique)
        let id = pac::FICR.deviceid(0).read() as u16;
        let address = if id == BROADCAST { 0xFFFE } else { id };

        Self {
            radio,
            rng: Rng::new(rng, Irqs),
            address,
            seq: 0,
        }
    }

    pub fn address(&self) -> u16 {
        self.address
    }

    /// Sends `payload` to every node, with CSMA-CA.
    pub async fn broadcast(&mut self, payload: &[u8]) -> Result<SendResult, PayloadTooLong> {
        self.unicast(BROADCAST, payload).await
    }

    /// Sends `payload` to node `dst`, with CSMA-CA, and waits for its ACK.
    pub async fn unicast(
        &mut self,
        dst: u16,
        payload: &[u8],
    ) -> Result<SendResult, PayloadTooLong> {
        let seq = self.seq;
        let ack_request = dst != BROADCAST;
        let mut packet = Packet::new();
        frame::write_data(&mut packet, seq, self.address, dst, ack_request, payload)?;
        self.seq = self.seq.wrapping_add(1);

        let mut be = MIN_BE;
        for attempts in 1..=1 + MAX_RETRIES {
            let mut random = [0u8];
            self.rng.fill_bytes(&mut random).await;
            // 2^be divides 256, so the modulo keeps the distribution uniform
            let units = random[0] as u32 % (1 << be);
            Timer::after(UNIT * units).await;

            // Err = CCA found the channel busy
            if self.radio.try_send(&mut packet).await.is_ok() {
                let acked = ack_request && self.wait_for_ack(seq).await;
                return Ok(SendResult {
                    sent: true,
                    attempts,
                    acked,
                });
            }
            be = (be + 1).min(MAX_BE);
        }
        Ok(SendResult {
            sent: false,
            attempts: 1 + MAX_RETRIES,
            acked: false,
        })
    }

    /// Listens for the ACK of frame `seq` for `ACK_WAIT`. Other frames are lost for now.
    async fn wait_for_ack(&mut self, seq: u8) -> bool {
        let deadline = Instant::now() + ACK_WAIT;
        loop {
            let mut packet = Packet::new();
            match with_deadline(deadline, self.radio.receive(&mut packet)).await {
                Err(_) => return false, // deadline passed
                Ok(Err(_)) => continue, // CRC failed
                Ok(Ok(())) => {}
            }
            if frame::read_ack(&packet) == Some(seq) {
                return true;
            }
        }
    }

    /// Waits for the next frame for us (or broadcast) until `deadline`. `None` = deadline
    /// passed. Skips corrupted frames (CRC), frames of other networks and frames for other
    /// nodes. Unicast frames for us are ACKed first. A frame still arriving at the deadline
    /// is lost.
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
                if data.ack_request && data.dst == self.address {
                    let mut ack = Packet::new();
                    frame::write_ack(&mut ack, data.seq);
                    // embassy only sends with a CCA: a busy channel loses the ACK
                    let _ = self.radio.try_send(&mut ack).await;
                }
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
