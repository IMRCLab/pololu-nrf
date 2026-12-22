//! Our 802.15.4 frames, built with the `ieee802154` crate: data frames with short (16-bit)
//! addresses, one shared PAN ID (PAN ID compression) and no security.

use byte::BytesExt;
use embassy_nrf::radio::ieee802154::Packet;
use ieee802154::mac::{
    Address, FooterMode, Frame, FrameContent, FrameSerDesContext, FrameType, FrameVersion, Header,
    PanId, ShortAddress,
};

/// Network ID shared by all our devices
pub const PAN_ID: u16 = 0x1234;

/// Destination address that every node accepts
pub const BROADCAST: u16 = 0xFFFF;

/// The payload doesn't fit into a packet, nothing was written
#[derive(Debug)]
pub struct PayloadTooLong;

/// Writes a data frame from `src` to `dst` into `packet`.
/// The radio adds the CRC itself, so there is no footer.
pub fn write_data(
    packet: &mut Packet,
    seq: u8,
    src: u16,
    dst: u16,
    payload: &[u8],
) -> Result<(), PayloadTooLong> {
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

    let mut buf = [0u8; Packet::CAPACITY as usize];
    let mut len = 0;
    buf.write_with(
        &mut len,
        frame,
        &mut FrameSerDesContext::no_security(FooterMode::None),
    )
    .map_err(|_| PayloadTooLong)?;
    packet.copy_from_slice(&buf[..len]);
    Ok(())
}

/// Addresses of a received data frame, and where its payload starts
pub struct Data {
    pub src: u16,
    pub dst: u16,
    pub payload_start: usize,
}

/// Reads a data frame of our network. `None` = something else (other PAN, other frame type,
/// long addresses, broken frame).
pub fn read_data(bytes: &[u8]) -> Option<Data> {
    let frame: Frame = bytes.read_with(&mut 0, FooterMode::None).ok()?;
    match (
        frame.header.frame_type,
        frame.header.destination,
        frame.header.source,
    ) {
        (
            FrameType::Data,
            Some(Address::Short(PanId(PAN_ID), ShortAddress(dst))),
            Some(Address::Short(_, ShortAddress(src))),
        ) => Some(Data {
            src,
            dst,
            payload_start: bytes.len() - frame.payload.len(),
        }),
        _ => None,
    }
}
