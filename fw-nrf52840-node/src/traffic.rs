//! Test traffic: listens all the time and sends a test frame every `PERIOD`,
//! alternating broadcast and unicast to the last node heard. Reports both over USB.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant};

use crate::csma::SendResult;
use crate::frame::BROADCAST;
use crate::radio::Node;

/// Time between two test frames
const PERIOD: Duration = Duration::from_millis(5);

pub enum Event {
    /// A test frame was sent, or dropped because the channel stayed busy
    Tx {
        src: u16,
        dst: u16,
        n: u32,
        result: SendResult,
    },
    /// A test frame for us (unicast or broadcast) was received
    Rx { src: u16, dst: u16, n: u32, lqi: u8 },
}

/// Events to report over USB. Full queue = event dropped.
pub static EVENTS: Channel<CriticalSectionRawMutex, Event, 16> = Channel::new();

/// Test frame payload: the counter `n` (u32, little-endian), so receivers can spot lost frames
#[embassy_executor::task]
pub async fn task(mut node: Node) {
    // Unicast target: the last node we heard. None until the first frame arrives
    let mut peer = None;
    let mut n: u32 = 0;
    let mut next_send = Instant::now() + PERIOD;

    loop {
        // Listen until it's time to send. Frames that arrive during the CSMA backoff
        // are kept by `node` and returned by the next `receive`
        match node.receive(next_send).await {
            Some(frame) => {
                // Not a test frame: ignore
                let Some(&bytes) = frame.payload().first_chunk::<4>() else {
                    continue;
                };
                peer = Some(frame.src);
                let _ = EVENTS.try_send(Event::Rx {
                    src: frame.src,
                    dst: frame.dst,
                    n: u32::from_le_bytes(bytes),
                    lqi: frame.lqi,
                });
            }
            None => {
                next_send += PERIOD;
                let payload = n.to_le_bytes();
                // Even n: broadcast, odd n: unicast (broadcast until we know a peer)
                let (dst, result) = match peer {
                    Some(peer) if n % 2 == 1 => (peer, node.unicast(peer, &payload).await),
                    _ => (BROADCAST, node.broadcast(&payload).await),
                };
                // 4 bytes always fit
                let Ok(result) = result else { continue };
                let _ = EVENTS.try_send(Event::Tx {
                    src: node.address(),
                    dst,
                    n,
                    result,
                });
                n = n.wrapping_add(1);
            }
        }
    }
}
