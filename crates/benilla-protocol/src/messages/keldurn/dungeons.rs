//! Native Keldurn build 10 dungeon channel, carried by `MSG_LOOKING_FOR_GROUP`.
//! Request layouts come from `0x14170f480`/`0x14170f870` and the adjacent senders;
//! selections and roles are validated again against the current server catalog by the app.

/// A desktop dungeon request. It cannot express positions, movement or client-side rewards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DungeonRequest {
    Hello(DungeonHelloVersion),
    Join {
        roles: u8,
        dungeons: Vec<u16>,
    },
    Leave,
    Counts,
    Answer {
        proposal: u32,
        accept: bool,
    },
    FindMore {
        dungeon: u16,
        tank: u8,
        healer: u8,
        damage: u8,
    },
    SetDestination(u16),
    Travel(TravelAction),
}

/// Admission selects the native hello version; legacy finder support remains available.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DungeonHelloVersion {
    #[default]
    Legacy,
    Extended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TravelAction {
    Enter,
    Return,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dungeon {
    pub id: u16,
    pub lookup_a: u32,
    pub lookup_b: u32,
    pub min_level: u8,
    pub max_level: u8,
    pub wing: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DungeonStatus {
    pub state: u8,
    pub reason: u8,
    pub roles: u8,
    pub dungeons: Vec<u16>,
    pub waited: u32,
    pub destination: u16,
    pub need_tank: u8,
    pub need_healer: u8,
    pub need_damage: u8,
    pub lockout: u32,
    pub stone_ban: u32,
    pub leader: bool,
    pub extended: Option<DungeonExtendedStatus>,
}

/// Native status TLV2 (`0x141704dd1..0x141704e30`), exactly the first 22 known bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DungeonExtendedStatus {
    pub selection: u16,
    pub tank: u16,
    pub healer: u16,
    pub damage: u16,
    pub roles: u8,
    pub eta: u32,
    pub cta: u8,
    pub bag: u8,
    pub insignias: u16,
    pub members: u8,
    pub capacity: u8,
    pub missing: u8,
    pub travel: bool,
    pub returning: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DungeonProposal {
    pub id: u32,
    pub dungeon: u16,
    pub role: u8,
    pub new_party: bool,
    pub members: u8,
    pub mixed: bool,
    pub seconds: u16,
    pub travel: bool,
    pub roulette: bool,
    pub cta: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionMember {
    pub guid: u64,
    pub name: String,
    pub role: u8,
    pub bot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DungeonCompletion {
    pub id: u64,
    pub dungeon: u16,
    pub duration: u32,
    pub flags: u8,
    pub bags: u16,
    pub gold: u32,
    pub insignias: u8,
    pub members: Vec<CompletionMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DungeonMessage {
    Catalog(Vec<Dungeon>),
    Counts(Vec<DungeonCounts>),
    Status(DungeonStatus),
    Proposal(DungeonProposal),
    Result {
        proposal: u32,
        code: u8,
    },
    Error {
        code: u8,
        value: u32,
    },
    Travel {
        dungeon: u16,
        action: u8,
        verdict: u8,
        seconds: u32,
    },
    Completion(DungeonCompletion),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DungeonCounts {
    pub dungeon: u16,
    pub solo: [u8; 3],
    pub group: [u8; 3],
}

/// Bounds-checked native payload reader. Unknown kinds/TLVs remain ignored by this channel;
/// malformed known messages produce no state update and never reach the stock LFG parser.
pub fn decode(kind: u8, payload: &[u8]) -> Option<DungeonMessage> {
    let mut r = Reader(payload);
    Some(match kind {
        101 => {
            let count = usize::from(r.u8()?);
            if count > 64 {
                return None;
            }
            let mut rows = Vec::with_capacity(crate::wire::capacity_hint(count, 64));
            for _ in 0..count {
                let row = Dungeon {
                    id: r.u16()?,
                    lookup_a: r.u32()?,
                    lookup_b: r.u32()?,
                    wing: r.u8()?,
                    min_level: r.u8()?,
                    max_level: r.u8()?,
                };
                // Native `0x141704293..0x141704367` appends rows without ID deduplication.
                rows.push(row);
            }
            DungeonMessage::Catalog(rows)
        }
        102 => {
            let state = r.u8()?;
            let reason = r.u8()?;
            let roles = r.u8()?;
            let count = usize::from(r.u8()?);
            if state > 5 || count > 64 {
                return None;
            }
            let mut dungeons = Vec::with_capacity(crate::wire::capacity_hint(count, 64));
            for _ in 0..count {
                dungeons.push(r.u16()?);
            }
            let mut status = DungeonStatus {
                state,
                reason,
                roles,
                dungeons,
                waited: r.u32()?,
                destination: r.u16()?,
                need_tank: r.u8()?,
                need_healer: r.u8()?,
                need_damage: r.u8()?,
                lockout: r.u32()?,
                stone_ban: r.u32()?,
                leader: r.boolean()?,
                extended: None,
            };
            while !r.0.is_empty() {
                let tag = r.u8()?;
                let len = usize::from(r.u16()?);
                let data = r.take(len)?;
                if tag == 2 {
                    if data.len() < 22 {
                        return None;
                    }
                    let mut t = Reader(data);
                    status.extended = Some(DungeonExtendedStatus {
                        selection: t.u16()?,
                        tank: t.u16()?,
                        healer: t.u16()?,
                        damage: t.u16()?,
                        roles: t.u8()?,
                        eta: t.u32()?,
                        cta: t.u8()?,
                        bag: t.u8()?,
                        insignias: t.u16()?,
                        members: t.u8()?,
                        capacity: t.u8()?,
                        missing: t.u8()?,
                        travel: t.boolean()?,
                        returning: t.boolean()?,
                    });
                }
            }
            DungeonMessage::Status(status)
        }
        103 => {
            let count = usize::from(r.u8()?);
            if count > 64 {
                return None;
            }
            let mut counts = Vec::with_capacity(crate::wire::capacity_hint(count, 64));
            for _ in 0..count {
                counts.push(DungeonCounts {
                    dungeon: r.u16()?,
                    solo: [r.u8()?, r.u8()?, r.u8()?],
                    group: [r.u8()?, r.u8()?, r.u8()?],
                });
            }
            DungeonMessage::Counts(counts)
        }
        104 => {
            let mut proposal = DungeonProposal {
                id: r.u32()?,
                dungeon: r.u16()?,
                role: r.u8()?,
                new_party: r.boolean()?,
                members: r.u8()?,
                mixed: r.boolean()?,
                seconds: r.u16()?,
                travel: false,
                roulette: false,
                cta: 0,
            };
            if proposal.id == 0 || ![1, 2, 4].contains(&proposal.role) {
                return None;
            }
            while !r.0.is_empty() {
                let tag = r.u8()?;
                let len = usize::from(r.u16()?);
                let data = r.take(len)?;
                if tag == 2 {
                    let mut t = Reader(data);
                    proposal.travel = t.boolean()?;
                    proposal.roulette = t.boolean()?;
                    proposal.cta = t.u8()?;
                }
            }
            DungeonMessage::Proposal(proposal)
        }
        105 => DungeonMessage::Result {
            proposal: r.u32()?,
            code: r.u8()?,
        },
        107 => DungeonMessage::Error {
            code: r.u8()?,
            value: r.u32()?,
        },
        108 => DungeonMessage::Travel {
            dungeon: r.u16()?,
            action: r.u8()?,
            verdict: r.u8()?,
            seconds: r.u32()?,
        },
        109 => {
            let id = r.u64()?;
            if id == 0 {
                return None;
            }
            let dungeon = r.u16()?;
            let duration = r.u32()?;
            let flags = r.u8()?;
            let bags = r.u16()?;
            let gold = r.u32()?;
            let insignias = r.u8()?;
            let count = usize::from(r.u8()?);
            if count > 5 {
                return None;
            }
            let mut members = Vec::with_capacity(crate::wire::capacity_hint(count, 5));
            for _ in 0..count {
                members.push(CompletionMember {
                    guid: r.u64()?,
                    name: r.name()?,
                    role: r.u8()?,
                    bot: r.boolean()?,
                });
            }
            DungeonMessage::Completion(DungeonCompletion {
                id,
                dungeon,
                duration,
                flags,
                bags,
                gold,
                insignias,
                members,
            })
        }
        _ => return None,
    })
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn boolean(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    fn name(&mut self) -> Option<String> {
        // Native `0x1417070e8..0x1417070fa` bounds the byte index before UTF-8 decoding.
        let end = self.0.iter().take(49).position(|b| *b == 0)?;
        let bytes = self.take(end + 1)?;
        let name = std::str::from_utf8(&bytes[..end]).ok()?;
        Some(name.to_owned())
    }
}

impl DungeonRequest {
    /// The complete `KLDN` body, or `None` for a structurally invalid request.
    pub fn encode(&self) -> Option<Vec<u8>> {
        let kind = match self {
            Self::Hello(_) => 1,
            Self::Join { roles, dungeons } => {
                if *roles == 0 || *roles & !7 != 0 || !(1..=3).contains(&dungeons.len()) {
                    return None;
                }
                if (dungeons.contains(&0) && dungeons.len() != 1)
                    || dungeons
                        .iter()
                        .enumerate()
                        .any(|(i, id)| dungeons[..i].contains(id))
                {
                    return None;
                }
                2
            }
            Self::Leave => 3,
            Self::Counts => 4,
            Self::Answer { proposal, .. } => {
                if *proposal == 0 {
                    return None;
                }
                5
            }
            Self::Travel(_) => 8,
            Self::FindMore {
                dungeon,
                tank,
                healer,
                damage,
            } => {
                if *dungeon == 0
                    || *tank > 1
                    || *healer > 1
                    || *damage > 3
                    || u16::from(*tank) + u16::from(*healer) + u16::from(*damage) == 0
                {
                    return None;
                }
                6
            }
            Self::SetDestination(dungeon) => {
                if *dungeon == 0 {
                    return None;
                }
                7
            }
        };
        let mut body = vec![b'K', b'L', b'D', b'N', 1, 1, kind];
        match self {
            Self::Hello(version) => body.push(match version {
                DungeonHelloVersion::Legacy => 1,
                DungeonHelloVersion::Extended => 2,
            }),
            Self::Join { roles, dungeons } => {
                body.push(*roles);
                body.push(dungeons.len() as u8);
                for id in dungeons {
                    body.extend(id.to_le_bytes());
                }
            }
            Self::Answer { proposal, accept } => {
                body.extend(proposal.to_le_bytes());
                body.push(u8::from(*accept));
            }
            Self::Travel(TravelAction::Enter) => body.push(1),
            Self::Travel(TravelAction::Return) => body.push(2),
            Self::FindMore {
                dungeon,
                tank,
                healer,
                damage,
            } => {
                body.extend(dungeon.to_le_bytes());
                body.extend([*tank, *healer, *damage]);
            }
            Self::SetDestination(dungeon) => body.extend(dungeon.to_le_bytes()),
            Self::Leave | Self::Counts => {}
        }
        Some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> Vec<u8> {
        let mut b = vec![3, 16, 5, 2];
        b.extend(1u16.to_le_bytes());
        b.extend(101u16.to_le_bytes());
        b.extend(42u32.to_le_bytes());
        b.extend(101u16.to_le_bytes());
        b.extend([1, 0, 3]);
        b.extend(60u32.to_le_bytes());
        b.extend(120u32.to_le_bytes());
        b.push(1);
        b
    }

    #[test]
    fn catalog_wings_are_bytes_and_status_reason_precedes_role_mask() {
        // Native record offsets 10,11,12 (`0x141704324`, `0x14170432d`, `0x141704336`).
        let record = [12, 0, 0x85, 9, 0, 0, 0x85, 1, 0, 0, 14, 10, 20];
        assert_eq!((record[10], record[11], record[12]), (14, 10, 20));
        let mut b = vec![1];
        b.extend(record);
        let Some(DungeonMessage::Catalog(rows)) = decode(101, &b) else {
            panic!("catalog rejected");
        };
        assert_eq!(
            rows[0],
            Dungeon {
                id: 12,
                lookup_a: 2437,
                lookup_b: 389,
                min_level: 10,
                max_level: 20,
                wing: 14
            }
        );
        for end in 0..b.len() {
            assert!(decode(101, &b[..end]).is_none());
        }
        let b = status();
        let Some(DungeonMessage::Status(s)) = decode(102, &b) else {
            panic!("status rejected");
        };
        assert_eq!((s.state, s.reason, s.roles), (3, 16, 5));
        assert_eq!(s.dungeons, [1, 101]);
        assert_eq!(s.waited, 42);
        assert_eq!(s.destination, 101);
        assert_eq!((s.need_tank, s.need_healer, s.need_damage), (1, 0, 3));
        assert_eq!((s.lockout, s.stone_ban, s.leader), (60, 120, true));
        for end in 0..b.len() {
            assert!(decode(102, &b[..end]).is_none());
        }
    }

    #[test]
    fn native_extended_status_decodes_travel_and_return_independently() {
        let mut b = status();
        let mut ext = Vec::new();
        for n in [101u16, 2, 3, 4] {
            ext.extend(n.to_le_bytes());
        }
        ext.push(5);
        ext.extend(900u32.to_le_bytes());
        ext.extend([2, 1]);
        ext.extend(6u16.to_le_bytes());
        ext.extend([5, 5, 0, 1, 0]);
        assert_eq!(ext.len(), 22);
        b.extend([2, 22, 0]);
        b.extend(&ext);
        let Some(DungeonMessage::Status(s)) = decode(102, &b) else {
            panic!("extended status rejected");
        };
        let s = s.extended.unwrap();
        assert_eq!(
            (s.selection, s.tank, s.healer, s.damage, s.roles, s.eta),
            (101, 2, 3, 4, 5, 900)
        );
        assert_eq!(
            (s.cta, s.bag, s.insignias, s.members, s.capacity, s.missing),
            (2, 1, 6, 5, 5, 0)
        );
        assert!(s.travel);
        assert!(!s.returning);
        *b.last_mut().unwrap() = 1;
        assert!(matches!(
            decode(102, &b),
            Some(DungeonMessage::Status(DungeonStatus {
                extended: Some(DungeonExtendedStatus {
                    travel: true,
                    returning: true,
                    ..
                }),
                ..
            }))
        ));
        b.pop();
        assert!(decode(102, &b).is_none());
        let mut future = status();
        future.extend([77, 3, 0, 9, 8, 7]);
        assert!(decode(102, &future).is_some());
    }

    #[test]
    fn counts_proposal_result_and_travel_keep_native_field_order() {
        let counts = [1, 101, 0, 1, 2, 3, 4, 5, 6];
        assert_eq!(
            decode(103, &counts),
            Some(DungeonMessage::Counts(vec![DungeonCounts {
                dungeon: 101,
                solo: [1, 2, 3],
                group: [4, 5, 6]
            }]))
        );
        let mut p = 0x11223344u32.to_le_bytes().to_vec();
        p.extend(101u16.to_le_bytes());
        p.extend([2, 1, 5, 0]);
        p.extend(25u16.to_le_bytes());
        for end in 0..p.len() {
            assert!(decode(104, &p[..end]).is_none());
        }
        p.extend([2, 3, 0, 1, 0, 4]);
        let Some(DungeonMessage::Proposal(proposal)) = decode(104, &p) else {
            panic!("proposal rejected");
        };
        assert_eq!(
            (
                proposal.id,
                proposal.dungeon,
                proposal.role,
                proposal.seconds
            ),
            (0x11223344, 101, 2, 25)
        );
        assert!(proposal.travel);
        assert!(!proposal.roulette);
        assert_eq!(proposal.cta, 4);
        assert_eq!(
            decode(105, &[0x44, 0x33, 0x22, 0x11, 6]),
            Some(DungeonMessage::Result {
                proposal: 0x11223344,
                code: 6
            })
        );
        assert_eq!(
            decode(107, &[12, 60, 0, 0, 0]),
            Some(DungeonMessage::Error {
                code: 12,
                value: 60
            })
        );
        assert_eq!(
            decode(108, &[101, 0, 2, 6, 30, 0, 0, 0]),
            Some(DungeonMessage::Travel {
                dungeon: 101,
                action: 2,
                verdict: 6,
                seconds: 30
            })
        );
        assert!(
            decode(109, &[1, 1, 1]).is_none(),
            "later CTA ack must never become completion"
        );
    }

    #[test]
    fn completion_bounds_member_count_utf8_and_terminated_names() {
        let mut b = 7u64.to_le_bytes().to_vec();
        b.extend(101u16.to_le_bytes());
        b.extend(900u32.to_le_bytes());
        b.push(3);
        b.extend(2u16.to_le_bytes());
        b.extend(12345u32.to_le_bytes());
        b.extend([8, 1]);
        b.extend(9u64.to_le_bytes());
        b.extend("Эльф".as_bytes());
        b.extend([0, 2, 0]);
        let Some(DungeonMessage::Completion(c)) = decode(109, &b) else {
            panic!("completion rejected");
        };
        assert_eq!(
            (
                c.id,
                c.dungeon,
                c.duration,
                c.flags,
                c.bags,
                c.gold,
                c.insignias
            ),
            (7, 101, 900, 3, 2, 12345, 8)
        );
        assert_eq!(c.members[0].name, "Эльф");
        for (name, expected) in [
            ("€".repeat(16), true),
            ("€".repeat(17), false),
            ("я".repeat(24), true),
            ("я".repeat(25), false),
        ] {
            let mut unicode = b[..31].to_vec();
            unicode.extend(name.as_bytes());
            unicode.extend([0, 2, 0]);
            assert_eq!(
                decode(109, &unicode).is_some(),
                expected,
                "{} UTF-8 bytes",
                name.len()
            );
        }
        let mut invalid = b[..31].to_vec();
        invalid.extend([0xff, 0, 2, 0]);
        assert!(decode(109, &invalid).is_none());
        let mut unterminated = b[..31].to_vec();
        unterminated.extend(b"fixture");
        assert!(decode(109, &unterminated).is_none());
        for end in 0..b.len() {
            assert!(decode(109, &b[..end]).is_none());
        }
        b[22] = 6;
        assert!(decode(109, &b).is_none());
        assert!(decode(101, &[65]).is_none());
        assert!(decode(103, &[65]).is_none());
    }

    #[test]
    fn native_catalog_retains_duplicate_ids_in_arrival_order() {
        let mut payload = vec![2];
        for (area, wing, low, high) in [(2437u32, 14u8, 10u8, 20u8), (796, 1, 30, 40)] {
            payload.extend(7u16.to_le_bytes());
            payload.extend(area.to_le_bytes());
            payload.extend(389u32.to_le_bytes());
            payload.extend([wing, low, high]);
        }
        let Some(DungeonMessage::Catalog(rows)) = decode(101, &payload) else {
            panic!("native catalog rows must be retained");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].id, rows[1].id), (7, 7));
        assert_eq!((rows[0].lookup_a, rows[1].lookup_a), (2437, 796));
        assert_eq!((rows[0].wing, rows[1].wing), (14, 1));
        assert_eq!((rows[0].min_level, rows[1].min_level), (10, 30));
        for end in 0..payload.len() {
            assert!(decode(101, &payload[..end]).is_none());
        }
    }

    #[test]
    fn native_requests_have_exact_envelopes_and_little_endian_fields() {
        for (request, suffix) in [
            (
                DungeonRequest::Hello(DungeonHelloVersion::Legacy),
                vec![1, 1],
            ),
            (
                DungeonRequest::Hello(DungeonHelloVersion::Extended),
                vec![1, 2],
            ),
            (
                DungeonRequest::Join {
                    roles: 5,
                    dungeons: vec![1, 101, 0x1234],
                },
                vec![2, 5, 3, 1, 0, 101, 0, 0x34, 0x12],
            ),
            (DungeonRequest::Leave, vec![3]),
            (DungeonRequest::Counts, vec![4]),
            (
                DungeonRequest::FindMore {
                    dungeon: 101,
                    tank: 1,
                    healer: 0,
                    damage: 2,
                },
                vec![6, 101, 0, 1, 0, 2],
            ),
            (DungeonRequest::SetDestination(101), vec![7, 101, 0]),
            (
                DungeonRequest::Answer {
                    proposal: 0x12345678,
                    accept: true,
                },
                vec![5, 0x78, 0x56, 0x34, 0x12, 1],
            ),
            (DungeonRequest::Travel(TravelAction::Enter), vec![8, 1]),
            (DungeonRequest::Travel(TravelAction::Return), vec![8, 2]),
        ] {
            let mut expected = b"KLDN\x01\x01".to_vec();
            expected.extend(suffix);
            assert_eq!(request.encode(), Some(expected));
        }
    }

    #[test]
    fn invalid_roles_and_selection_never_produce_wire_bytes() {
        for (roles, dungeons) in [
            (0, vec![1]),
            (8, vec![1]),
            (1, vec![]),
            (1, vec![1, 2, 3, 4]),
            (1, vec![1, 1]),
            (1, vec![0, 1]),
        ] {
            assert!(DungeonRequest::Join { roles, dungeons }.encode().is_none());
        }
        assert!(DungeonRequest::Answer {
            proposal: 0,
            accept: false
        }
        .encode()
        .is_none());
        assert!(DungeonRequest::Join {
            roles: 4,
            dungeons: vec![0]
        }
        .encode()
        .is_some());
    }
}
