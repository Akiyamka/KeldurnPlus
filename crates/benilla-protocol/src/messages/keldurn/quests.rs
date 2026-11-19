//! Native Keldurn's version-1 channel 3 quest-log messages. The descriptor's twenty fields
//! remain unchanged; these records address physical slots 20..39 in a session overlay.
//!
//! Native parser `0x141705060`, record helper `0x141706e60`: kind 101 is exactly 268 bytes
//! including the envelope, kind 102 is 21, and kind 103 is capacity-only (8). The hello
//! serializer `0x144d426f0` writes kind 1 followed by the literal `questlog40`.

use std::io;

use super::KeldurnEnvelope;
use crate::messages::QuestLogSlot;

pub const CHANNEL: u8 = 3;
pub const HELLO_KIND: u8 = 1;
pub const HELLO_PAYLOAD: &[u8] = b"questlog40";
pub const FIRST_EXTRA_SLOT: u8 = 20;
pub const EXTRA_SLOTS: usize = 20;
pub const MAX_CAPACITY: u8 = 40;

/// One wire record, with the counter word decoded in precisely the stock quest-slot format.
/// The raw quest id is retained, including zero; applying it is the session overlay's job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeldurnExtraQuestRecord {
    pub slot: u8,
    pub quest: QuestLogSlot,
}

/// The three supported server messages. Kind 103 carries no slot and cannot mean removal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeldurnExtraQuestMessage {
    Snapshot {
        capacity: u8,
        records: Box<[KeldurnExtraQuestRecord; EXTRA_SLOTS]>,
    },
    Update {
        capacity: u8,
        record: KeldurnExtraQuestRecord,
    },
    Capacity {
        capacity: u8,
    },
}

impl KeldurnExtraQuestMessage {
    /// The server's limit appears at absolute byte 7 in every supported message.
    pub fn capacity(&self) -> u8 {
        match self {
            Self::Snapshot { capacity, .. }
            | Self::Update { capacity, .. }
            | Self::Capacity { capacity } => *capacity,
        }
    }

    /// Decode channel 3 only. Unknown channels, versions and kinds are unhandled; malformed
    /// known messages fail atomically, before a caller can update session state.
    pub fn decode(envelope: KeldurnEnvelope<'_>) -> io::Result<Option<Self>> {
        if envelope.version != 1 || envelope.channel != CHANNEL {
            return Ok(None);
        }
        let expected = match envelope.kind {
            101 => 1 + EXTRA_SLOTS * 13,
            102 => 14,
            103 => 1,
            _ => return Ok(None),
        };
        let payload = envelope.payload;
        if payload.len() != expected {
            return Err(invalid("incorrect channel 3 message length"));
        }
        let capacity = payload[0];
        if !(FIRST_EXTRA_SLOT..=MAX_CAPACITY).contains(&capacity) {
            return Err(invalid("quest-log capacity is outside 20..40"));
        }
        Ok(Some(match envelope.kind {
            101 => {
                let empty = KeldurnExtraQuestRecord {
                    slot: FIRST_EXTRA_SLOT,
                    quest: QuestLogSlot {
                        quest_id: 0,
                        counters: [0; 4],
                        state: 0,
                        timer: 0,
                    },
                };
                let mut records = [empty; EXTRA_SLOTS];
                for (i, bytes) in payload[1..].as_chunks::<13>().0.iter().enumerate() {
                    let record = read_record(bytes)?;
                    if usize::from(record.slot - FIRST_EXTRA_SLOT) != i {
                        return Err(invalid("quest snapshot slots are not sequential 20..39"));
                    }
                    records[i] = record;
                }
                Self::Snapshot {
                    capacity,
                    records: Box::new(records),
                }
            }
            102 => Self::Update {
                capacity,
                record: read_record(&payload[1..])?,
            },
            103 => Self::Capacity { capacity },
            _ => unreachable!("known channel 3 kind was checked above"),
        }))
    }
}

/// Called only for a complete 13-byte record, after its containing message's strict length check.
fn read_record(bytes: &[u8]) -> io::Result<KeldurnExtraQuestRecord> {
    let slot = bytes[0];
    if !(FIRST_EXTRA_SLOT..MAX_CAPACITY).contains(&slot) {
        return Err(invalid("extra quest slot is outside 20..39"));
    }
    let word = |i| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let packed = word(5);
    Ok(KeldurnExtraQuestRecord {
        slot,
        quest: QuestLogSlot {
            quest_id: word(1),
            counters: std::array::from_fn(|i| ((packed >> (6 * i)) & 0x3f) as u8),
            state: (packed >> 24) as u8,
            timer: word(9),
        },
    })
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(kind: u8, payload: &[u8]) -> io::Result<Option<KeldurnExtraQuestMessage>> {
        KeldurnExtraQuestMessage::decode(KeldurnEnvelope {
            version: 1,
            channel: CHANNEL,
            kind,
            payload,
        })
    }

    fn record(slot: u8, id: u32, packed: u32, timer: u32) -> Vec<u8> {
        [
            vec![slot],
            id.to_le_bytes().to_vec(),
            packed.to_le_bytes().to_vec(),
            timer.to_le_bytes().to_vec(),
        ]
        .concat()
    }

    #[test]
    fn snapshot_has_twenty_physical_records_even_when_capacity_is_twenty() {
        let mut payload = vec![20];
        for slot in 20..40 {
            payload.extend(record(slot, u32::from(slot) + 1000, 0, 0));
        }
        let Some(KeldurnExtraQuestMessage::Snapshot { capacity, records }) =
            decode(101, &payload).unwrap()
        else {
            panic!("snapshot");
        };
        assert_eq!(capacity, 20);
        assert_eq!(records[0].slot, 20);
        assert_eq!(records[19].slot, 39);
        assert_eq!(records[19].quest.quest_id, 1039);
        payload[1 + 7 * 13] = 28;
        assert!(
            decode(101, &payload).is_err(),
            "duplicate/out-of-order slot must reject the whole snapshot"
        );
    }

    #[test]
    fn update_decodes_all_four_six_bit_counters_and_the_separate_state_byte() {
        let packed = 1 | (17 << 6) | (42 << 12) | (63 << 18) | (0xa3 << 24);
        let payload = [vec![40], record(39, 1234, packed, 1_700_000_123)].concat();
        let Some(KeldurnExtraQuestMessage::Update { capacity, record }) =
            decode(102, &payload).unwrap()
        else {
            panic!("update");
        };
        assert_eq!(capacity, 40);
        assert_eq!(record.slot, 39);
        assert_eq!(
            record.quest,
            QuestLogSlot {
                quest_id: 1234,
                counters: [1, 17, 42, 63],
                state: 0xa3,
                timer: 1_700_000_123,
            }
        );
    }

    #[test]
    fn capability_is_capacity_only_and_truncated_or_extended_known_messages_fail() {
        for capacity in 20..=40 {
            assert_eq!(
                decode(103, &[capacity]).unwrap(),
                Some(KeldurnExtraQuestMessage::Capacity { capacity })
            );
        }
        for capacity in [0, 19, 41, 255] {
            assert!(decode(103, &[capacity]).is_err());
        }
        for (kind, expected) in [(101, 261), (102, 14), (103, 1)] {
            for len in 0..=expected + 1 {
                if len != expected {
                    assert!(decode(kind, &vec![40; len]).is_err());
                }
            }
        }
        for slot in [0, 19, 40, 255] {
            let payload = [vec![40], record(slot, 0, 0, 0)].concat();
            assert!(decode(102, &payload).is_err());
        }
        assert!(decode(104, b"future kind").unwrap().is_none());
        assert!(decode(HELLO_KIND, HELLO_PAYLOAD).unwrap().is_none());
    }
}
