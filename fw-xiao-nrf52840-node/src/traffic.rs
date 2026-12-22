//! Test traffic: broadcasts a counter every `PERIOD`.

use embassy_time::{Duration, Ticker};

use crate::radio::Node;

const PERIOD: Duration = Duration::from_millis(100);

/// Payload: the counter `n` (u32, little-endian), so receivers can spot lost frames
#[embassy_executor::task]
pub async fn task(mut node: Node) {
    let mut ticker = Ticker::every(PERIOD);
    let mut n: u32 = 0;
    loop {
        ticker.next().await;
        // 4 bytes always fit; a busy channel just skips this frame for now
        let _ = node.broadcast(&n.to_le_bytes()).await;
        n = n.wrapping_add(1);
    }
}
