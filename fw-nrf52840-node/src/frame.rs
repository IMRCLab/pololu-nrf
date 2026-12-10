//! Our 802.15.4 frame format. All fields little-endian:
//! | frame control (2) | seq (1) | PAN ID (2) | dst (2) | src (2) | payload |

/// Network ID shared by all our devices
pub const PAN_ID: u16 = 0x1234;

/// Destination address that every node accepts
pub const BROADCAST: u16 = 0xFFFF;

/// Data frame, PAN ID compression, short dst + src address, frame version 1 (2006)
const FRAME_CONTROL: u16 = 0x9841;

pub const HEADER_LEN: usize = 9;

pub struct Header {
    pub seq: u8,
    pub dst: u16,
    pub src: u16,
}

impl Header {
    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let [fc0, fc1] = FRAME_CONTROL.to_le_bytes();
        let [pan0, pan1] = PAN_ID.to_le_bytes();
        let [dst0, dst1] = self.dst.to_le_bytes();
        let [src0, src1] = self.src.to_le_bytes();
        [fc0, fc1, self.seq, pan0, pan1, dst0, dst1, src0, src1]
    }

    /// Splits one of our frames into header and payload. `None` = not ours.
    pub fn parse(frame: &[u8]) -> Option<(Header, &[u8])> {
        let (h, payload) = frame.split_first_chunk::<HEADER_LEN>()?;

        let fc = u16::from_le_bytes([h[0], h[1]]);
        let pan = u16::from_le_bytes([h[3], h[4]]);
        let dst = u16::from_le_bytes([h[5], h[6]]);
        let src = u16::from_le_bytes([h[7], h[8]]);

        if fc != FRAME_CONTROL || pan != PAN_ID {
            return None;
        }
        let header = Header {
            seq: h[2],
            dst,
            src,
        };
        Some((header, payload))
    }
}
