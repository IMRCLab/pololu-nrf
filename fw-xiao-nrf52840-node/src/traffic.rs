//! Test traffic: sends a counter every `PERIOD` and listens in between. The counter goes
//! alternately to everyone (broadcast) and to the last node heard (unicast).
//! Reports both over USB.

use embassy_time::{Duration, Instant};

use crate::radio::{BROADCAST, Node};
use crate::usb::{EVENTS, Event};

const PERIOD: Duration = Duration::from_millis(100);

/// Payload: the counter `n` (u32, little-endian), so receivers can spot lost frames
#[embassy_executor::task]
pub async fn task(mut node: Node) {
    // Unicast target: the last node we heard. None until the first frame arrives
    let mut peer = None;
    let mut n: u32 = 0;
    let mut next_send = Instant::now() + PERIOD;
    loop {
        // Listen until it's time to send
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
                    attempts: result.attempts,
                    sent: result.sent,
                    tries: result.tries,
                    acked: result.acked,
                });
                n = n.wrapping_add(1);
            }
        }
    }
}
