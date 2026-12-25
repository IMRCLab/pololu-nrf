//! 802.15.4 frames, read and built with the `ieee802154` crate. Our data frames have short
//! (16-bit) addresses, one shared PAN ID (PAN ID compression) and no security.

use byte::BytesExt;
#[cfg(feature = "tx")]
use embassy_nrf::radio::ieee802154::Packet;
use ieee802154::mac::{Address, FooterMode, Frame, FrameType, PanId, ShortAddress};

/// Network ID shared by all our devices
pub const PAN_ID: u16 = 0x1234;

/// What a received frame is
pub enum Kind<'a> {
    /// Data frame of our network. With `ack_request` the receiver must answer with an ACK
    Data {
        seq: u8,
        dst: u16,
        src: u16,
        ack_request: bool,
        payload: &'a [u8],
    },
    /// ACK for the frame with sequence number `seq` (ACKs carry no addresses)
    Ack { seq: u8 },
    /// Anything else, with its PAN ID if it has one
    Foreign { pan: Option<u16> },
}

/// Reads a frame without its CRC (the radio checks and removes it).
pub fn read(bytes: &[u8]) -> Kind<'_> {
    let Ok(frame) = bytes.read_with::<Frame>(&mut 0, FooterMode::None) else {
        return Kind::Foreign { pan: None };
    };
    let header = frame.header;
    match (header.frame_type, header.destination, header.source) {
        (
            FrameType::Data,
            Some(Address::Short(PanId(PAN_ID), ShortAddress(dst))),
            Some(Address::Short(_, ShortAddress(src))),
        ) => Kind::Data {
            seq: header.seq,
            dst,
            src,
            ack_request: header.ack_request,
            payload: frame.payload,
        },
        (FrameType::Acknowledgement, _, _) => Kind::Ack { seq: header.seq },
        _ => Kind::Foreign {
            pan: header.destination.or(header.source).map(|a| a.pan_id().0),
        },
    }
}

/// Writes a data frame from `src` to `dst` (no ACK requested) into `packet`.
/// Returns `false` if the payload doesn't fit.
#[cfg(feature = "tx")]
pub fn write_data(packet: &mut Packet, seq: u8, src: u16, dst: u16, payload: &[u8]) -> bool {
    use ieee802154::mac::{FrameContent, FrameSerDesContext, FrameVersion, Header};

    let frame = Frame {
        header: Header {
            frame_type: FrameType::Data,
            frame_pending: false,
            ack_request: false,
            pan_id_compress: true,
            seq_no_suppress: false,
            ie_present: false,
            version: FrameVersion::Ieee802154_2006,
            seq,
            destination: Some(Address::Short(PanId(PAN_ID), ShortAddress(dst))),
            source: Some(Address::Short(PanId(PAN_ID), ShortAddress(src))),
            auxiliary_security_header: None,
        },
        content: FrameContent::Data,
        payload,
        footer: [0; 2],
    };
    // The radio adds the CRC itself, so there is no footer
    let mut buf = [0u8; Packet::CAPACITY as usize];
    let mut len = 0;
    let context = &mut FrameSerDesContext::no_security(FooterMode::None);
    if buf.write_with(&mut len, frame, context).is_err() {
        return false;
    }
    packet.copy_from_slice(&buf[..len]);
    true
}
