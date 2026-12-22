//! Test traffic: broadcasts a counter every `PERIOD` and listens in between.
//! Reports both over USB.

use embassy_time::{Duration, Instant};

use crate::radio::{BROADCAST, Node};
use crate::usb::{EVENTS, Event};

const PERIOD: Duration = Duration::from_millis(100);

/// Payload: the counter `n` (u32, little-endian), so receivers can spot lost frames
#[embassy_executor::task]
pub async fn task(mut node: Node) {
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
                let _ = EVENTS.try_send(Event::Rx {
                    src: frame.src,
                    dst: frame.dst,
                    n: u32::from_le_bytes(bytes),
                    lqi: frame.lqi,
                });
            }
            None => {
                next_send += PERIOD;
                // 4 bytes always fit
                let Ok(sent) = node.broadcast(&n.to_le_bytes()).await else {
                    continue;
                };
                let _ = EVENTS.try_send(Event::Tx {
                    src: node.address(),
                    dst: BROADCAST,
                    n,
                    sent,
                });
                n = n.wrapping_add(1);
            }
        }
    }
}
