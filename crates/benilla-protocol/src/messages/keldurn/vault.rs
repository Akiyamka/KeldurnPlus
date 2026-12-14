//! Keldurn's guild vault on extension channel 6, as the browser client speaks it
//! (recorded 2026-12-13; notes in the workspace's `keldurn-analysis/guild-vault/PROTOCOL.md`).
//!
//! The vault opens with an ordinary `CMSG_GAMEOBJ_USE` on the vault object; the server answers
//! with [`Message::State`] only for a session that sent [`Request::Hello`]. Every change the
//! server accepts is answered with a fresh state. Fields whose meaning is not settled stay raw.

pub const CHANNEL: u8 = 6;

/// Every mutating request starts with the guild id and the revision of the last state; the
/// server bumps the revision on each change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub guild_id: u32,
    pub revision: u64,
}

impl Stamp {
    fn put(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.guild_id.to_le_bytes());
        out.extend_from_slice(&self.revision.to_le_bytes());
    }
}

/// A position on the player's side in wire numbering (`ui_items::wire_pos`), or a vault
/// position as (tab, slot).
pub type Pos = (u8, u8);

/// The server picks the destination: the withdraw's `ff ff`.
pub const ANY_POS: Pos = (0xff, 0xff);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Hello,
    /// Kind 2, an item from the player's bags into the vault.
    Deposit {
        stamp: Stamp,
        from: Pos,
        to: Pos,
        item_guid_low: u32,
        /// 0 moves the whole stack (both captured moves sent 0).
        count: u32,
    },
    /// Kind 2, an item from the vault into the player's bags: into `to` (wire bag, slot), or
    /// wherever the server finds room. The flag byte is "the destination is on the vault's side":
    /// the deposit sets it, the withdrawal clears it. Live: `01 | 00 1c | 00 | 14 08` accepted,
    /// the same with flag 1 refused (error 0x08).
    Withdraw {
        stamp: Stamp,
        from: Pos,
        to: Option<Pos>,
        item_guid_low: u32,
        count: u32,
    },
    DepositMoney(Stamp, u32),
    WithdrawMoney(Stamp, u32),
    /// Kind 6: tab, icon index, a byte that was zero, name. Live: icon 3 sent, and the state
    /// echoed it after the name ([`VaultTab::icon`]).
    RenameTab {
        stamp: Stamp,
        tab: u8,
        icon: u8,
        name: String,
    },
    /// Kind 7, one rank's rights on one tab (0..5) or, as tab [`MONEY_TAB`], its money limit.
    /// Recorded: `01 00 | 01 | 0 | 0` (rank 1, tab 0 to "view", 0 items) and
    /// `01 06 | 00 | 0 | 10000` (rank 1, 1 gold per day).
    SetRights {
        stamp: Stamp,
        rank: u8,
        tab: u8,
        rights: TabRights,
    },
    /// Kind 5, buy the next tab. Never recorded: kind 5 is the one unused kind between 2 and 10,
    /// and a stamp alone is a guess. It spends the guild's money.
    BuyTab(Stamp),
    /// Kind 8, no stamp: the item log of a tab (0..5) or, as [`MONEY_TAB`], the money log.
    RequestLog(u8),
    /// Kind 10, no payload: the rank rights, message of the day and roster ([`Settings`]).
    RequestSettings,
    Close,
}

/// The tab index that stands for the money settings and log.
pub const MONEY_TAB: u8 = 6;

/// One rank's entry for one tab, or for the money ([`MONEY_TAB`]), as kind 3 lists it and kind 7
/// sets it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabRights {
    /// Bit flags as far as seen: 1 view, 2 deposit; 3 was the default, 0 the guild master's.
    pub state: u8,
    pub items_per_day: u32,
    /// The money entry's gold per day, in copper; zero on every tab entry seen.
    pub copper_per_day: u32,
}

impl TabRights {
    fn put(self, out: &mut Vec<u8>) {
        out.push(self.state);
        out.extend_from_slice(&self.items_per_day.to_le_bytes());
        out.extend_from_slice(&self.copper_per_day.to_le_bytes());
    }
}

impl Request {
    /// The kind and payload, without the KLDN envelope.
    pub fn encode(&self) -> (u8, Vec<u8>) {
        let mut out = Vec::new();
        let kind = match self {
            Self::Hello => 0,
            Self::Deposit {
                stamp,
                from,
                to,
                item_guid_low,
                count,
            } => {
                stamp.put(&mut out);
                // Direction 0, source, flag 1 (the destination is a vault slot), destination.
                out.extend_from_slice(&[0, from.0, from.1, 1, to.0, to.1]);
                out.extend_from_slice(&item_guid_low.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
                2
            }
            Self::Withdraw {
                stamp,
                from,
                to,
                item_guid_low,
                count,
            } => {
                stamp.put(&mut out);
                let to = to.unwrap_or(ANY_POS);
                out.extend_from_slice(&[1, from.0, from.1, 0, to.0, to.1]);
                out.extend_from_slice(&item_guid_low.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
                2
            }
            Self::DepositMoney(stamp, copper) | Self::WithdrawMoney(stamp, copper) => {
                stamp.put(&mut out);
                out.extend_from_slice(&copper.to_le_bytes());
                if matches!(self, Self::DepositMoney(..)) {
                    3
                } else {
                    4
                }
            }
            Self::RenameTab {
                stamp,
                tab,
                icon,
                name,
            } => {
                stamp.put(&mut out);
                out.extend_from_slice(&[*tab, *icon, 0]);
                out.extend_from_slice(name.as_bytes());
                out.push(0);
                6
            }
            Self::SetRights {
                stamp,
                rank,
                tab,
                rights,
            } => {
                stamp.put(&mut out);
                out.extend_from_slice(&[*rank, *tab]);
                rights.put(&mut out);
                7
            }
            Self::BuyTab(stamp) => {
                stamp.put(&mut out);
                5
            }
            Self::RequestLog(tab) => {
                out.push(*tab);
                8
            }
            Self::RequestSettings => 10,
            Self::Close => 9,
        };
        (kind, out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultItem {
    pub slot: u8,
    pub item_guid_low: u32,
    pub entry: u32,
    pub count: u32,
    /// Zero in the capture: likely random property and suffix or charges.
    pub unknown: [u8; 8],
    /// `"-1 0 0 0 0 "` in the capture.
    pub text_a: String,
    /// Twenty-one `"0 "` in the capture: likely the enchantment slots.
    pub text_b: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultTab {
    pub name: String,
    /// The icon index that kind 6 sets (live: 3 sent, 3 echoed).
    pub icon: u8,
    pub unknown: u8,
    pub items: Vec<VaultItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultState {
    pub stamp: Stamp,
    pub money: u32,
    /// The 16 bytes between the tab count and the first tab, raw. Seen:
    /// `00 00 01 03`, `ffffffff`, `ffffffff`, `a0860100` (100000). Likely viewer rights, the
    /// remaining item and money withdrawals (unlimited) and the next tab's price.
    pub header: [u8; 16],
    pub tabs: Vec<VaultTab>,
}

impl VaultState {
    /// The next tab's price in copper, header bytes 12..16 (100000, 10 gold, in the capture).
    pub fn tab_price(&self) -> u32 {
        u32::from_le_bytes(self.header[12..16].try_into().unwrap())
    }
}

/// One rank's rights, a 64-byte block of kind 3: the rank, then six tabs and the money entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankRights {
    pub rank: u8,
    pub tabs: [TabRights; 6],
    pub money: TabRights,
}

/// Kind 3. The answer to kind 10 carries a roster after the ranks, shaped like
/// `SMSG_GUILD_ROSTER` (a u32, the member count, message of the day, guild info, rank flags,
/// members); the answer to kind 7 stops after the ranks. The tail is kept raw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub ranks: Vec<RankRights>,
    pub motd: Option<String>,
    pub tail: Vec<u8>,
}

/// One log line (kind 2): when, who, what. `kind` 2 is an item moved, 3 a money deposit; 5 was
/// logged once when the vault was first opened. The 24-byte payload is kept for the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub time: u32,
    pub player_guid_low: u32,
    pub player: String,
    pub kind: u8,
    pub payload: [u8; 24],
}

/// An item log line's payload: from and to as (tab, slot), with `0xff` for the player's side,
/// then the item guid twice, the entry and the count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemMove {
    pub from: Pos,
    pub to: Pos,
    pub entry: u32,
    pub count: u32,
}

impl LogEntry {
    pub fn item_move(&self) -> Option<ItemMove> {
        let p = &self.payload;
        let word = |at: usize| u32::from_le_bytes(p[at..at + 4].try_into().unwrap());
        (self.kind == 2).then(|| ItemMove {
            from: (p[0], p[1]),
            to: (p[2], p[3]),
            entry: word(12),
            count: word(16),
        })
    }

    /// The money line's amount in copper, the payload's last word.
    pub fn copper(&self) -> u32 {
        u32::from_le_bytes(self.payload[20..24].try_into().unwrap())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Log {
    pub tab: u8,
    pub entries: Vec<LogEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// Kind 0, the answer to the hello; `01` in the capture.
    HelloAck(Vec<u8>),
    /// Kind 4, the refusal of the last change, a one-byte code. Live: 0x07 for a withdrawal of
    /// an item no longer there, 0x08 for a withdrawal into a bag slot with flag 1, 0x0d for a
    /// kind 7 sent 30 µs after the previous answer (values the browser saves fine; possibly
    /// "busy", unconfirmed).
    Error(u8),
    State(VaultState),
    Log(Log),
    Settings(Settings),
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
    }
    fn cstring(&mut self) -> Option<String> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let text = String::from_utf8_lossy(&self.0[..end]).into_owned();
        self.0 = &self.0[end + 1..];
        Some(text)
    }
}

fn decode_state(payload: &[u8]) -> Option<VaultState> {
    let mut r = Reader(payload);
    let stamp = Stamp {
        guild_id: r.u32()?,
        revision: r.u64()?,
    };
    let money = r.u32()?;
    let tab_count = r.u8()?;
    let header = r.take(16)?.try_into().ok()?;
    let mut tabs = Vec::with_capacity(usize::from(tab_count));
    for _ in 0..tab_count {
        let name = r.cstring()?;
        let icon = r.u8()?;
        let unknown = r.u8()?;
        let count = r.u8()?;
        let mut items = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            items.push(VaultItem {
                slot: r.u8()?,
                item_guid_low: r.u32()?,
                entry: r.u32()?,
                count: r.u32()?,
                unknown: r.take(8)?.try_into().ok()?,
                text_a: r.cstring()?,
                text_b: r.cstring()?,
            });
        }
        tabs.push(VaultTab {
            name,
            icon,
            unknown,
            items,
        });
    }
    // A longer state is a layout we have not seen (several tabs, say); refuse it rather than
    // show something half-read.
    r.0.is_empty().then_some(VaultState {
        stamp,
        money,
        header,
        tabs,
    })
}

fn rights(r: &mut Reader) -> Option<TabRights> {
    Some(TabRights {
        state: r.u8()?,
        items_per_day: r.u32()?,
        copper_per_day: r.u32()?,
    })
}

fn decode_settings(payload: &[u8]) -> Option<Settings> {
    let mut r = Reader(payload);
    let count = r.u8()?;
    let mut ranks = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let rank = r.u8()?;
        let mut tabs = [TabRights::default(); 6];
        for tab in &mut tabs {
            *tab = rights(&mut r)?;
        }
        ranks.push(RankRights {
            rank,
            tabs,
            money: rights(&mut r)?,
        });
    }
    let tail = r.0.to_vec();
    // The roster's head: a u32, the member count, then the message of the day.
    let motd = (tail.len() > 8)
        .then(|| Reader(&tail[8..]).cstring())
        .flatten();
    Some(Settings { ranks, motd, tail })
}

fn decode_log(payload: &[u8]) -> Option<Log> {
    let mut r = Reader(payload);
    let tab = r.u8()?;
    let count = r.u8()?;
    let mut entries = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        entries.push(LogEntry {
            time: r.u32()?,
            player_guid_low: r.u32()?,
            player: r.cstring()?,
            kind: r.u8()?,
            payload: r.take(24)?.try_into().ok()?,
        });
    }
    r.0.is_empty().then_some(Log { tab, entries })
}

pub fn decode(kind: u8, payload: &[u8]) -> Option<Message> {
    match kind {
        0 => Some(Message::HelloAck(payload.to_vec())),
        4 => match payload {
            [code] => Some(Message::Error(*code)),
            _ => None,
        },
        1 => decode_state(payload).map(Message::State),
        2 => decode_log(payload).map(Message::Log),
        3 => decode_settings(payload).map(Message::Settings),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    const GUILD: u32 = 0x0001_641c;

    // Server bodies recorded from the browser client, without the 7-byte envelope.
    const EMPTY: &str =
        "1c6401000100000000000000000000000100000103ffffffffffffffffa0860100546162203100000000";
    const WITH_ITEM: &str = "1c6401000200000000000000000000000100000103ffffffffffffffffa086010054616220310000000100ee880f01b22f00000500000000000000000000002d312030203020302030200030203020302030203020302030203020302030203020302030203020302030203020302030203020302000";
    const ONE_COPPER: &str =
        "1c6401000400000000000000010000000100000103ffffffffffffffffa0860100546162203100000000";

    #[test]
    fn recorded_states_decode() {
        let Some(Message::State(empty)) = decode(1, &hex(EMPTY)) else {
            panic!("empty vault state");
        };
        assert_eq!(
            empty.stamp,
            Stamp {
                guild_id: GUILD,
                revision: 1
            }
        );
        assert_eq!(empty.money, 0);
        assert_eq!(empty.tabs.len(), 1);
        assert_eq!(empty.tabs[0].name, "Tab 1");
        assert_eq!(empty.tabs[0].icon, 0);
        assert_eq!(empty.tab_price(), 100_000);
        assert!(empty.tabs[0].items.is_empty());
        assert_eq!(&empty.header[12..], &100_000u32.to_le_bytes());

        let Some(Message::State(full)) = decode(1, &hex(WITH_ITEM)) else {
            panic!("vault state with an item");
        };
        assert_eq!(full.stamp.revision, 2);
        let item = &full.tabs[0].items[0];
        assert_eq!(
            (item.slot, item.item_guid_low, item.entry, item.count),
            (0, 0x010f_88ee, 12210, 5)
        );
        assert_eq!(item.unknown, [0; 8]);
        assert_eq!(item.text_a, "-1 0 0 0 0 ");
        assert_eq!(item.text_b, "0 ".repeat(21));

        let Some(Message::State(copper)) = decode(1, &hex(ONE_COPPER)) else {
            panic!("vault state with money");
        };
        assert_eq!((copper.stamp.revision, copper.money), (4, 1));

        assert_eq!(decode(0, &[1]), Some(Message::HelloAck(vec![1])));
    }

    #[test]
    fn truncated_or_padded_states_are_refused() {
        let body = hex(WITH_ITEM);
        for len in 0..body.len() {
            assert!(decode(1, &body[..len]).is_none(), "{len}");
        }
        let mut padded = body;
        padded.push(0);
        assert!(decode(1, &padded).is_none());
    }

    #[test]
    fn requests_match_the_recorded_bytes() {
        let stamp = |revision| Stamp {
            guild_id: GUILD,
            revision,
        };
        assert_eq!(Request::Hello.encode(), (0, vec![]));
        assert_eq!(Request::Close.encode(), (9, vec![]));
        assert_eq!(
            Request::Deposit {
                stamp: stamp(1),
                from: (0x14, 7),
                to: (0, 0),
                item_guid_low: 0x010f_88ee,
                count: 0,
            }
            .encode(),
            (
                2,
                hex("1c6401000100000000000000001407010000ee880f0100000000")
            )
        );
        assert_eq!(
            Request::Withdraw {
                stamp: stamp(2),
                from: (0, 0),
                to: None,
                item_guid_low: 0x010f_88ee,
                count: 0,
            }
            .encode(),
            (
                2,
                hex("1c640100020000000000000001000000ffffee880f0100000000")
            )
        );
        // The chosen bag slot with the flag clear, accepted live (flag 1 was refused).
        assert_eq!(
            Request::Withdraw {
                stamp: stamp(2),
                from: (0, 0),
                to: Some((0x14, 7)),
                item_guid_low: 0x010f_88ee,
                count: 0,
            }
            .encode(),
            (
                2,
                hex("1c6401000200000000000000010000001407ee880f0100000000")
            )
        );
        assert_eq!(
            Request::DepositMoney(stamp(3), 1).encode(),
            (3, hex("1c640100030000000000000001000000"))
        );
        assert_eq!(
            Request::WithdrawMoney(stamp(4), 1).encode(),
            (4, hex("1c640100040000000000000001000000"))
        );
        assert_eq!(
            Request::RenameTab {
                stamp: stamp(5),
                tab: 0,
                icon: 0,
                name: "Main".into(),
            }
            .encode(),
            (6, hex("1c64010005000000000000000000004d61696e00"))
        );
    }

    // Kind 3 after the first kind 7 (rank 1, tab 0 set to view, 0 items); the answer to kind 10
    // differs only in rank 1 tab 0 and the roster tail.
    const RANKS_AFTER_SET: &str = "050000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001010000000000000000030a00000000000000030a00000000000000030a00000000000000030a00000000000000030a0000000000000000000000000000000002030a00000000000000030a00000000000000030a00000000000000030a00000000000000030a00000000000000030a000000000000000000000000000000000303000000000000000003000000000000000003000000000000000003000000000000000003000000000000000003000000000000000000000000000000000004030000000000000000030000000000000000030000000000000000030000000000000000030000000000000000030000000000000000000000000000000000";
    const ITEM_LOG: &str = "00029beb1e6b4a4e8b00506c617965726f6e6500020000ff01ee880f01ee880f01b22f0000050000000000000095eb1e6b4a4e8b00506c617965726f6e650002ff070000ee880f01ee880f01b22f00000500000000000000";
    const MONEY_LOG: &str = "0602a5eb1e6b4a4e8b00506c617965726f6e650003ffffffff00000000000000000000000000000000010000005eea1e6b4a4e8b00506c617965726f6e650005ffff00ff0000000000000000000000000000000000000000";

    #[test]
    fn recorded_rank_rights_decode() {
        let Some(Message::Settings(settings)) = decode(3, &hex(RANKS_AFTER_SET)) else {
            panic!("rank rights");
        };
        assert_eq!(settings.ranks.len(), 5);
        assert!(settings.tail.is_empty());
        let gm = &settings.ranks[0];
        assert_eq!(gm.rank, 0);
        assert_eq!(gm.tabs[0], TabRights::default());
        let officer = &settings.ranks[1];
        assert_eq!(officer.rank, 1);
        assert_eq!(
            officer.tabs[0],
            TabRights {
                state: 1,
                items_per_day: 0,
                copper_per_day: 0
            }
        );
        assert_eq!(
            officer.tabs[1],
            TabRights {
                state: 3,
                items_per_day: 10,
                copper_per_day: 0
            }
        );
        assert_eq!(settings.ranks[3].tabs[5].items_per_day, 0);
        assert_eq!(settings.ranks[4].rank, 4);
    }

    #[test]
    fn recorded_logs_decode() {
        let Some(Message::Log(items)) = decode(2, &hex(ITEM_LOG)) else {
            panic!("item log");
        };
        assert_eq!((items.tab, items.entries.len()), (0, 2));
        assert_eq!(items.entries[0].player, "Playerone");
        assert_eq!(items.entries[0].player_guid_low, 0x008b_4e4a);
        // Newest first: the withdrawal, then the deposit from the player's side.
        assert_eq!(
            items.entries[0].item_move(),
            Some(ItemMove {
                from: (0, 0),
                to: (0xff, 1),
                entry: 12210,
                count: 5
            })
        );
        assert_eq!(items.entries[1].item_move().unwrap().from, (0xff, 7));
        let Some(Message::Log(money)) = decode(2, &hex(MONEY_LOG)) else {
            panic!("money log");
        };
        assert_eq!(money.tab, MONEY_TAB);
        assert_eq!((money.entries[0].kind, money.entries[0].copper()), (3, 1));
        assert_eq!(money.entries[1].kind, 5);
        assert!(money.entries[0].item_move().is_none());
    }

    #[test]
    fn rights_and_log_requests_match_the_recorded_bytes() {
        let stamp = |revision| Stamp {
            guild_id: GUILD,
            revision,
        };
        assert_eq!(
            Request::SetRights {
                stamp: stamp(6),
                rank: 1,
                tab: 0,
                rights: TabRights {
                    state: 1,
                    items_per_day: 0,
                    copper_per_day: 0
                },
            }
            .encode(),
            (7, hex("1c64010006000000000000000100010000000000000000"))
        );
        assert_eq!(
            Request::SetRights {
                stamp: stamp(7),
                rank: 1,
                tab: MONEY_TAB,
                rights: TabRights {
                    state: 0,
                    items_per_day: 0,
                    copper_per_day: 10_000
                },
            }
            .encode(),
            (7, hex("1c64010007000000000000000106000000000010270000"))
        );
        assert_eq!(Request::RequestLog(0).encode(), (8, vec![0]));
        assert_eq!(Request::RequestLog(6).encode(), (8, vec![6]));
        assert_eq!(Request::RequestSettings.encode(), (10, vec![]));
        // Guesses, never recorded.
        assert_eq!(
            Request::BuyTab(stamp(9)).encode(),
            (5, hex("1c6401000900000000000000"))
        );
        assert_eq!(
            Request::RenameTab {
                stamp: stamp(9),
                tab: 0,
                icon: 3,
                name: "Mats".into(),
            }
            .encode(),
            (
                6,
                hex("1c6401000900000000000000000300")
                    .into_iter()
                    .chain(*b"Mats\0")
                    .collect()
            )
        );
    }

    /// The answer to kind 10 carries the roster after the ranks; the ranks read the same.
    #[test]
    fn the_settings_answer_keeps_its_roster_raw_and_reads_the_motd() {
        const WITH_ROSTER: &str = "050000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001030a00000000000000030a00000000000000030a00000000000000030a00000000000000030a00000000000000030a0000000000000000000000000000000002030a00000000000000030a00000000000000030a00000000000000030a00000000000000030a00000000000000030a0000000000000000000000000000000003030000000000000000030000000000000000030000000000000000030000000000000000030000000000000000030000000000000000000000000000000000040300000000000000000300000000000000000300000000000000000300000000000000000300000000000000000300000000000000000000000000000000001b423b9e070000004e6f206d657373616765207365742e000005000000fff10f00fff10f004300000043000000430000004a4e8b000000000001506c617965726f6e6500000000002c01ef050000000096508b0000000000014d656d62726100040000001c050a0000000000ad508b0000000000014d656d62726200040000001d090a00000000006d4c8b0000000000004d656d626300040000002602010600002fb7c33e0000434e8b0000000000004d656d626572640004000000250bef0500006e7f5a3f0000d02f8c0000000000004d656d62726500040000001c082c000000bbd1673f0000d52f8c0000000000004d656d62726600040000001e022c00000062df673f0000";
        let Some(Message::Settings(settings)) = decode(3, &hex(WITH_ROSTER)) else {
            panic!("rank rights with a roster");
        };
        assert_eq!(settings.ranks.len(), 5);
        assert_eq!(settings.ranks[1].tabs[0].state, 3);
        assert_eq!(settings.tail.len(), 264);
        assert_eq!(settings.motd.as_deref(), Some("No message set."));
    }

    #[test]
    fn errors_are_one_byte_codes() {
        assert_eq!(decode(4, &[0x0d]), Some(Message::Error(0x0d)));
        assert_eq!(decode(4, &[]), None);
        assert_eq!(decode(4, &[1, 2]), None);
        // The live state after renaming with icon 3: "Professions Reagents", icon 3, no items.
        let live = hex("1c6401001800000000000000650000000100000103ffffffffffffffffa086010050726f66657373696f6e732052656167656e7473000300\
00");
        let Some(Message::State(state)) = decode(1, &live) else {
            panic!("live state");
        };
        assert_eq!(state.money, 101);
        assert_eq!(state.tabs[0].name, "Professions Reagents");
        assert_eq!(state.tabs[0].icon, 3);
    }
}
