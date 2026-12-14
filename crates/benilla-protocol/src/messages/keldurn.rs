//! Keldurn multiplexes its versioned extensions inside `MSG_LOOKING_FOR_GROUP`.
//! Recognizing the magic must precede the stock LFG parser, whose permissive reader would
//! otherwise interpret `KLDN` as a clamped player count.

pub mod battlegrounds;
pub mod dungeons;
pub mod quests;
pub mod vault;

use std::io;

/// The 23-bit world-frame size includes the four-byte client opcode and seven-byte envelope.
pub const MAX_KELDURN_PAYLOAD: usize = 0x7f_ffff - 4 - 7;

/// Build a version-1 extension body. Channel-specific builders validate their own grammar;
/// the transport preserves unknown channel/kind values so it can serve independent extensions.
/// Native build 10's serializers at `0x14170f2f0` and `0x144d426f0` use this envelope.
pub fn keldurn_extension(channel: u8, kind: u8, payload: &[u8]) -> io::Result<Vec<u8>> {
    if payload.len() > MAX_KELDURN_PAYLOAD {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Keldurn extension exceeds the world-frame size limit",
        ));
    }
    let mut body = Vec::with_capacity(7 + payload.len());
    body.extend_from_slice(b"KLDN");
    body.extend_from_slice(&[1, channel, kind]);
    body.extend_from_slice(payload);
    Ok(body)
}

/// A recognized Keldurn message. Keep its bytes even when the envelope is truncated or uses a
/// future version, so it cannot fall through into the unrelated stock LFG parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeldurnExtension {
    bytes: Vec<u8>,
}

/// The supported envelope; each channel owns the grammar of its payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeldurnEnvelope<'a> {
    pub version: u8,
    pub channel: u8,
    pub kind: u8,
    pub payload: &'a [u8],
}

impl KeldurnExtension {
    pub(super) fn from_bytes(bytes: &[u8]) -> Self {
        debug_assert!(bytes.starts_with(b"KLDN"));
        Self {
            bytes: bytes.to_vec(),
        }
    }

    /// The whole recognized body, including its magic and any unsupported header.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Version 1 is `KLDN`, version, channel, kind, then channel-specific bytes. A malformed or
    /// unsupported envelope is still a recognized extension, but exposes no decodable payload.
    pub fn envelope(&self) -> Option<KeldurnEnvelope<'_>> {
        if self.bytes.len() < 7 || self.bytes[4] != 1 {
            return None;
        }
        Some(KeldurnEnvelope {
            version: self.bytes[4],
            channel: self.bytes[5],
            kind: self.bytes[6],
            payload: &self.bytes[7..],
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::messages::{opcode, parse_server_with_tail, ServerPacket};
    use crate::SessionEvent;

    #[test]
    fn keldurn_channels_are_recognized_without_stock_lfg_side_effects() {
        for channel in [1, 2, 3, 5, 255] {
            let body = [b'K', b'L', b'D', b'N', 1, channel, 101, 20, 0, 8];
            let (packet, tail) =
                parse_server_with_tail(opcode::MSG_LOOKING_FOR_GROUP, &body).unwrap();
            assert_eq!(tail, 0);
            let ServerPacket::KeldurnExtension(extension) = &packet else {
                panic!("the extension reached the stock LFG parser");
            };
            let envelope = extension.envelope().unwrap();
            assert_eq!(
                (envelope.version, envelope.channel, envelope.kind),
                (1, channel, 101)
            );
            assert_eq!(envelope.payload, &[20, 0, 8]);
            assert_eq!(extension.bytes(), body);
            let events = crate::decode(packet);
            let [SessionEvent::KeldurnExtension(delivered)] = events.as_slice() else {
                panic!("extension was not delivered exactly once");
            };
            assert_eq!(delivered.bytes(), body);
        }
    }

    #[test]
    fn truncated_and_future_extensions_stay_recognized_and_leave_no_tail() {
        for body in [
            b"KLDN".as_slice(),
            b"KLDN\x01",
            b"KLDN\x01\x03",
            b"KLDN\x02\x03\x65data",
        ] {
            let (packet, tail) =
                parse_server_with_tail(opcode::MSG_LOOKING_FOR_GROUP, body).unwrap();
            assert_eq!(tail, 0);
            let ServerPacket::KeldurnExtension(extension) = &packet else {
                panic!("not Keldurn");
            };
            assert!(extension.envelope().is_none());
            assert_eq!(extension.bytes(), body);
            let events = crate::decode(packet);
            let [SessionEvent::KeldurnExtension(delivered)] = events.as_slice() else {
                panic!("malformed envelope lost its opaque delivery");
            };
            assert_eq!(delivered.bytes(), body);
        }
    }

    #[test]
    fn a_long_extension_run_never_becomes_dropped_packets_and_stock_lfg_still_works() {
        for _ in 0..1100 {
            let packet =
                crate::messages::parse_server(opcode::MSG_LOOKING_FOR_GROUP, b"KLDN\x01\xff\xff")
                    .unwrap();
            assert!(matches!(
                crate::decode(packet).as_slice(),
                [SessionEvent::KeldurnExtension(_)]
            ));
        }
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend(7u32.to_le_bytes());
        let (packet, tail) = parse_server_with_tail(opcode::MSG_LOOKING_FOR_GROUP, &body).unwrap();
        assert_eq!(tail, 0);
        let events = crate::decode(packet);
        let [SessionEvent::LfgResults(results)] = events.as_slice() else {
            panic!("stock LFG lost");
        };
        assert_eq!(results.count, Some(0));
        assert_eq!(results.total, Some(7));
        assert!(results.entries.is_empty());
    }

    #[test]
    fn outgoing_envelope_preserves_binary_payload_and_unknown_extensions() {
        for (channel, kind, payload) in [
            (1, 1, &[2][..]),
            (3, 1, &b"questlog40"[..]),
            (255, 0, &[0, 255, 0, 128][..]),
        ] {
            let body = super::keldurn_extension(channel, kind, payload).unwrap();
            assert_eq!(&body[..7], &[b'K', b'L', b'D', b'N', 1, channel, kind]);
            assert_eq!(&body[7..], payload);
            let extension = super::KeldurnExtension::from_bytes(&body);
            let envelope = extension.envelope().unwrap();
            assert_eq!((envelope.channel, envelope.kind), (channel, kind));
            assert_eq!(envelope.payload, payload);
        }
    }

    #[test]
    fn outgoing_rejects_oversized_payload_before_building_a_body() {
        let payload = vec![0; super::MAX_KELDURN_PAYLOAD + 1];
        assert_eq!(
            super::keldurn_extension(3, 1, &payload).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
}
