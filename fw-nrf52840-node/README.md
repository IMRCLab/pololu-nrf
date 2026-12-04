# fw-nrf52840-node

Test node for 802.15.4 swarm communication on the **nRF52840 Dongle**.
Every node listens all the time and sends a test frame every 100 ms, alternating
**broadcast** and **unicast** to the last node it heard. Channel access is a minimal
CSMA-CA (random backoff from the hardware RNG, then one clear channel check), without ACKs.

Setup, building and flashing are the same as for the
[sniffer](../fw-nrf52840-sniffer/README.md), except for the features:

```bash
cargo run --release                   # channel busy: drop the frame
cargo run --release --features retry  # channel busy: retry with a longer backoff
```

## Protocol

Frames use the sniffer's format ([`frame.rs`](src/frame.rs)), PAN `0x1234`, channel 25.

- **Address:** each node takes its short address from the chip's factory ID, so all
  nodes run the same firmware. It is also the dongle's USB serial number.
- **Broadcast:** `dst = 0xffff`, every node accepts it. **Unicast:** `dst` = the
  receiver's address. Frames for other addresses are ignored.
- **Payload:** a `u32` counter `n` (little-endian), +1 per test frame, so receivers can
  count lost frames.
- **CSMA-CA** ([`csma.rs`](src/csma.rs)): wait 0..2^BE−1 × 320 µs (BE starts at 3),
  check the channel. Clear: send. Busy: give up, or with the `retry`
  feature try again with BE + 1 (max 5), up to 4 retries.
  The radio listens during the backoff. It is half-duplex: during the CCA and
  while sending it hears nothing.

## USB output

One line per event on `/dev/ttyACM*`:

```
TX src=0x3a7c dst=0xffff n=12 attempts=1 sent    sent after 1 channel check
TX src=0x3a7c dst=0x91e0 n=13 attempts=5 busy    dropped: channel busy every time
RX src=0x91e0 dst=0xffff n=40 lqi=187            received a frame for us
```

## Measuring loss

Flash two (or more) nodes and the sniffer (`--features rx`), plug all of them in, then:

```bash
python3 ../tools/nrf-comm/log.py --duration 60      # writes run-<date>-<time>.csv
python3 ../tools/nrf-comm/plot.py run-*.csv         # prints a summary, saves run-....png
```

Requires `pyserial` and `matplotlib`. `log.py` finds the dongles by USB ID, so no
port names are needed. `plot.py` counts a frame as **lost** on a link if the sender
reported it `sent` but the receiver never logged it, and as **duplicate** if a
receiver logged it twice.
