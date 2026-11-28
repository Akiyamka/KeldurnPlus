//! Keldurn's battleground queue protocol on extension channel 2, as used by the
//! official client's `!!KeldurnPort/BG.lua`.

pub const CHANNEL: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Battleground {
    AlteracValley = 1,
    WarsongGulch = 2,
    ArathiBasin = 3,
}

impl Battleground {
    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::AlteracValley),
            2 => Some(Self::WarsongGulch),
            3 => Some(Self::ArathiBasin),
            _ => None,
        }
    }

    pub fn map_id(self) -> u32 {
        match self {
            Self::AlteracValley => 30,
            Self::WarsongGulch => 489,
            Self::ArathiBasin => 529,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Hello,
    Subscribe(bool),
    Join(Battleground, bool),
    Leave(Battleground),
}

impl Request {
    /// The kind and payload, without the KLDN envelope.
    pub fn encode(self) -> (u8, Vec<u8>) {
        match self {
            // Bit 1 permits mercenary assignment. Bit 0 enables recruitment alerts.
            Self::Hello => (1, vec![2]),
            Self::Subscribe(on) => (3, vec![u8::from(on)]),
            Self::Join(bg, group) => {
                let flags = if group {
                    1
                } else if bg == Battleground::AlteracValley {
                    0
                } else {
                    2
                };
                (2, vec![bg as u8, flags])
            }
            Self::Leave(bg) => (5, vec![bg as u8]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueCounts {
    pub battleground: Battleground,
    pub min_level: u8,
    pub max_level: u8,
    pub alliance: u8,
    pub horde: u8,
    pub running: u8,
    pub flags: u8,
}

impl QueueCounts {
    pub fn disabled(self) -> bool {
        self.flags & 4 != 0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Counts {
        rows: Vec<QueueCounts>,
        hour_state: u8,
        hour_seconds: u32,
    },
    JoinResult(Battleground, u8),
}

pub fn decode(kind: u8, payload: &[u8]) -> Option<Message> {
    match (kind, payload) {
        (10, [n @ 0..=3, rest @ ..]) if rest.len() == usize::from(*n) * 7 + 5 => {
            let (rows, hour) = rest.split_at(usize::from(*n) * 7);
            let mut seen = 0u8;
            let rows = rows
                .chunks_exact(7)
                .map(|row| {
                    let battleground = Battleground::from_id(row[0])?;
                    let bit = 1 << battleground as u8;
                    if seen & bit != 0 {
                        return None;
                    }
                    seen |= bit;
                    Some(QueueCounts {
                        battleground,
                        min_level: row[1],
                        max_level: row[2],
                        alliance: row[3],
                        horde: row[4],
                        running: row[5],
                        flags: row[6],
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Message::Counts {
                rows,
                hour_state: hour[0],
                hour_seconds: u32::from_le_bytes(hour[1..].try_into().ok()?),
            })
        }
        (12, [id, code]) => Some(Message::JoinResult(Battleground::from_id(*id)?, *code)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_wire_layout_and_malformed_counts() {
        use Battleground::{AlteracValley, WarsongGulch};
        assert_eq!(Request::Hello.encode(), (1, vec![2]));
        assert_eq!(Request::Subscribe(true).encode(), (3, vec![1]));
        assert_eq!(
            Request::Join(AlteracValley, false).encode(),
            (2, vec![1, 0])
        );
        assert_eq!(Request::Join(WarsongGulch, false).encode(), (2, vec![2, 2]));
        assert_eq!(Request::Join(WarsongGulch, true).encode(), (2, vec![2, 1]));
        assert_eq!(Request::Leave(WarsongGulch).encode(), (5, vec![2]));
        assert_eq!(
            decode(12, &[2, 6]),
            Some(Message::JoinResult(WarsongGulch, 6))
        );

        let body = [1, 2, 10, 19, 4, 6, 1, 4, 2, 0x2c, 1, 0, 0];
        let Some(Message::Counts {
            rows,
            hour_state: 2,
            hour_seconds: 300,
        }) = decode(10, &body)
        else {
            panic!("valid battleground counts");
        };
        assert_eq!(rows[0].battleground, WarsongGulch);
        assert!(rows[0].disabled());
        assert_eq!(
            (rows[0].alliance, rows[0].horde, rows[0].running),
            (4, 6, 1)
        );

        for len in 0..body.len() {
            assert!(decode(10, &body[..len]).is_none());
        }
        let mut unknown = body;
        unknown[1] = 4;
        assert!(decode(10, &unknown).is_none());
    }
}
