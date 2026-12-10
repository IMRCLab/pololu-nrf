//! Minimal unslotted CSMA-CA (IEEE 802.15.4 style, without ACKs):
//! wait a random backoff, check the channel (CCA), send if clear.
//! If busy: give up, or with the `retry` feature retry with a longer backoff window.
//! The radio listens during the backoff, so only the CCA and sending itself are deaf.
//! A frame still arriving when the backoff ends is received completely first.

use embassy_nrf::mode::Async;
use embassy_nrf::radio::ieee802154::{Packet, Radio};
use embassy_nrf::rng::Rng;
use embassy_time::{Duration, Instant};

use crate::radio::listen_until;

/// One backoff period: 20 symbols of 16 µs (802.15.4 default `aUnitBackoffPeriod`), 320 µs
const UNIT: Duration = Duration::from_micros(320);
/// Backoff exponent of the first attempt: wait 0..2^3-1 units
const MIN_BE: u8 = 3;
/// Largest backoff exponent: wait at most 2^5-1 units
const MAX_BE: u8 = 5;
/// Retries after the first busy channel (802.15.4 default `macMaxCSMABackoffs`)
const MAX_RETRIES: u8 = if cfg!(feature = "retry") { 4 } else { 0 };

pub struct SendResult {
    /// `false` = the channel was busy every time, the frame was not sent
    pub sent: bool,
    /// Number of channel checks (CCA), 1 = sent or given up on the first try
    pub attempts: u8,
}

/// Sends `packet` once the channel is clear.
/// Without the `retry` feature, a busy channel drops it right away.
/// Frames received during the backoff are passed to `on_receive`.
pub async fn send(
    radio: &mut Radio<'_>,
    rng: &mut Rng<'_, Async>,
    packet: &mut Packet,
    mut on_receive: impl FnMut(Packet),
) -> SendResult {
    let max_attempts = 1 + MAX_RETRIES;
    let mut be = MIN_BE;
    for attempts in 1..=max_attempts {
        let mut random = [0u8];
        rng.fill_bytes(&mut random).await;
        // 2^be divides 256, so the modulo keeps the distribution uniform
        let units = random[0] as u32 % (1 << be);

        // Listen instead of idling
        let end = Instant::now() + UNIT * units;
        while Instant::now() < end {
            if let Some(rx) = listen_until(radio, end).await {
                on_receive(rx);
            }
        }

        // Err = CCA found the channel busy
        if radio.try_send(packet).await.is_ok() {
            return SendResult {
                sent: true,
                attempts,
            };
        }
        be = (be + 1).min(MAX_BE);
    }
    SendResult {
        sent: false,
        attempts: max_attempts,
    }
}
