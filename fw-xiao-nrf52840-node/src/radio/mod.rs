//! IEEE 802.15.4 node on the nRF52840 radio.
//! For now: broadcast with a single channel check (no backoff, no retries).

mod frame;

use embassy_nrf::radio::ieee802154::{Packet, Radio};
use embassy_nrf::{Peri, bind_interrupts, pac, peripherals};

use frame::{BROADCAST, PayloadTooLong};

bind_interrupts!(struct Irqs {
    RADIO => embassy_nrf::radio::InterruptHandler<peripherals::RADIO>;
});

/// 802.15.4 channel to use (11..=26)
const CHANNEL: u8 = 25;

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

    /// Sends `payload` to every node if the channel is clear.
    /// `Ok(false)` = the channel was busy, nothing was sent.
    pub async fn broadcast(&mut self, payload: &[u8]) -> Result<bool, PayloadTooLong> {
        let mut packet = Packet::new();
        frame::write_data(&mut packet, self.seq, self.address, BROADCAST, payload)?;
        self.seq = self.seq.wrapping_add(1);
        Ok(self.radio.try_send(&mut packet).await.is_ok())
    }
}
