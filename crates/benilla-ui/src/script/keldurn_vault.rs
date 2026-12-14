//! VM data and typed actions for the Keldurn guild vault window (`KeldurnVault` addon).
//!
//! The host replaces the snapshot whenever the vault changes and bumps its generation; the addon
//! polls `KeldurnVaultSnapshot(known)` from `OnUpdate`, which returns `nil` while the
//! generation is unchanged, the way the Keldurn Finder polls its own snapshot.

use mlua::Lua;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultIntent {
    Close,
    /// A bag item (Lua bag and 1-based slot) into vault tab `tab` (0-based), slot `slot` (0-based).
    /// From the player's bank, `via` names the free bag slot the item passes through.
    Deposit {
        bag: i64,
        slot: u32,
        tab: u8,
        vault_slot: u8,
        via: Option<(i64, u32)>,
    },
    /// A vault item to another vault slot, through the free bag slot `via` (Lua bag, 1-based).
    Move {
        from: (u8, u8),
        to: (u8, u8),
        via: (i64, u32),
    },
    /// `bag_slot`: a Lua bag and 1-based slot to land in, or `None` for wherever there is room.
    Withdraw {
        tab: u8,
        vault_slot: u8,
        bag_slot: Option<(i64, u32)>,
    },
    DepositMoney(u32),
    WithdrawMoney(u32),
    /// Name and icon index of a tab (0-based).
    RenameTab {
        tab: u8,
        icon: u8,
        name: String,
    },
    /// One rank's rights on a tab (0..5) or, as tab 6, its money limit.
    SetRights {
        rank: u8,
        tab: u8,
        state: u8,
        items_per_day: u32,
        copper_per_day: u32,
    },
    BuyTab,
    /// A tab's item log (0..5) or, as 6, the money log.
    RequestLog(u8),
    RequestSettings,
}

#[derive(Clone, Debug, Default)]
pub struct VaultItemView {
    pub slot: u8,
    pub entry: u32,
    pub count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct VaultTabView {
    pub name: String,
    /// The icon index the server keeps for the tab; the addon maps it to a texture.
    pub icon: u8,
    pub items: Vec<VaultItemView>,
}

/// One rank's entry for a tab or the money: state flags, items per day, copper per day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RightsView {
    pub state: u8,
    pub items_per_day: u32,
    pub copper_per_day: u32,
}

#[derive(Clone, Debug, Default)]
pub struct RankView {
    pub rank: u8,
    pub tabs: [RightsView; 6],
    pub money: RightsView,
}

#[derive(Clone, Debug, Default)]
pub struct LogLineView {
    pub time: u32,
    pub player: String,
    pub kind: u8,
    /// For an item line: the item, its count, and whether it came from the player's side.
    pub entry: u32,
    pub count: u32,
    pub deposit: bool,
    /// For a money line: the amount in copper.
    pub copper: u32,
    /// The raw payload in hex, for kinds the addon does not name.
    pub raw: String,
}

#[derive(Clone, Debug, Default)]
pub struct LogView {
    pub tab: u8,
    pub lines: Vec<LogLineView>,
}

/// A rank setting the server refused (kind 4 after kind 7): the values the user asked for, so the
/// options view can show them again with the code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefusalView {
    pub rank: u8,
    /// 0..5 a tab, 6 the money.
    pub tab: u8,
    pub rights: RightsView,
    pub code: u8,
}

#[derive(Clone, Debug, Default)]
pub struct VaultSnapshot {
    pub generation: u64,
    pub open: bool,
    pub money: u32,
    /// The next tab's price in copper, from the state.
    pub tab_price: u32,
    pub tabs: Vec<VaultTabView>,
    /// The rank rights, once kind 3 has arrived this session.
    pub ranks: Option<Vec<RankView>>,
    /// The last log the server sent.
    pub log: Option<LogView>,
    /// Rank settings the server refused since they were last sent.
    pub refusals: Vec<RefusalView>,
    pub notice: Option<String>,
}

/// The icon of the vault item the addon holds (`KeldurnVaultAction("hold", texture)`), which the
/// host's cursor shows in place of the pointer, as it shows a held payload's icon. The engine's
/// cursor payloads are the player's own; a vault item is not one, so it stays out of them.
#[derive(Default)]
struct VaultHeldIcon(Option<String>);

impl super::UiScript {
    pub fn set_vault_snapshot(&self, snapshot: VaultSnapshot) {
        self.lua().set_app_data(snapshot);
    }

    /// The held vault item's icon path, if the addon holds one.
    pub fn vault_held_icon(&self) -> Option<String> {
        self.lua()
            .app_data_ref::<VaultHeldIcon>()
            .and_then(|held| held.0.clone())
    }
}

fn snapshot_table(lua: &Lua, snapshot: &VaultSnapshot) -> mlua::Result<mlua::Table> {
    let table = lua.create_table()?;
    table.set("generation", snapshot.generation)?;
    table.set("open", snapshot.open)?;
    table.set("money", snapshot.money)?;
    table.set("tab_price", snapshot.tab_price)?;
    table.set("notice", snapshot.notice.as_deref())?;
    let rights = |r: &RightsView| -> mlua::Result<mlua::Table> {
        let t = lua.create_table()?;
        t.set("state", r.state)?;
        t.set("items", r.items_per_day)?;
        t.set("copper", r.copper_per_day)?;
        Ok(t)
    };
    if let Some(ranks) = &snapshot.ranks {
        let list = lua.create_table()?;
        for rank in ranks {
            let row = lua.create_table()?;
            let tabs = lua.create_table()?;
            for (i, tab) in rank.tabs.iter().enumerate() {
                // Keyed by the 0-based tab, as the protocol numbers them.
                tabs.raw_set(i as i64, rights(tab)?)?;
            }
            row.set("tabs", tabs)?;
            row.set("money", rights(&rank.money)?)?;
            // Keyed by the rank number: 0 the guild master, 1.. the others.
            list.raw_set(i64::from(rank.rank), row)?;
        }
        table.set("ranks", list)?;
    }
    let refusals = lua.create_table()?;
    for (i, refusal) in snapshot.refusals.iter().enumerate() {
        let r = rights(&refusal.rights)?;
        r.set("rank", refusal.rank)?;
        r.set("tab", refusal.tab)?;
        r.set("code", refusal.code)?;
        refusals.raw_set(i + 1, r)?;
    }
    table.set("refusals", refusals)?;
    if let Some(log) = &snapshot.log {
        let t = lua.create_table()?;
        t.set("tab", log.tab)?;
        let lines = lua.create_table()?;
        for (i, line) in log.lines.iter().enumerate() {
            let l = lua.create_table()?;
            l.set("time", line.time)?;
            l.set("player", line.player.as_str())?;
            l.set("kind", line.kind)?;
            l.set("entry", line.entry)?;
            l.set("count", line.count)?;
            l.set("deposit", line.deposit)?;
            l.set("copper", line.copper)?;
            l.set("raw", line.raw.as_str())?;
            lines.raw_set(i + 1, l)?;
        }
        t.set("lines", lines)?;
        table.set("log", t)?;
    }
    let tabs = lua.create_table()?;
    for (index, tab) in snapshot.tabs.iter().enumerate() {
        let entry = lua.create_table()?;
        entry.set("name", tab.name.as_str())?;
        entry.set("icon", tab.icon)?;
        let items = lua.create_table()?;
        for item in &tab.items {
            let row = lua.create_table()?;
            row.set("entry", item.entry)?;
            row.set("count", item.count)?;
            // Keyed by the 0-based vault slot, so the addon reads `items[slot]`.
            items.raw_set(i64::from(item.slot), row)?;
        }
        entry.set("items", items)?;
        tabs.raw_set(index + 1, entry)?;
    }
    table.set("tabs", tabs)?;
    Ok(table)
}

fn byte(value: Option<i64>) -> Option<u8> {
    value.and_then(|v| u8::try_from(v).ok())
}

fn copper(value: Option<f64>) -> Option<u32> {
    value
        .filter(|v| v.is_finite() && *v >= 1.0 && *v <= f64::from(u32::MAX))
        .map(|v| v as u32)
}

pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
    lua.set_app_data(VaultSnapshot::default());
    lua.set_app_data(VaultHeldIcon::default());
    lua.globals().set(
        "KeldurnVaultSnapshot",
        lua.create_function(|lua, known: Option<f64>| {
            let snapshot = lua.app_data_ref::<VaultSnapshot>().expect("vault snapshot");
            if known == Some(snapshot.generation as f64) {
                return Ok(None);
            }
            snapshot_table(lua, &snapshot).map(Some)
        })?,
    )?;
    lua.globals().set(
        "KeldurnVaultAction",
        lua.create_function(
            |lua,
             (verb, a, b, c, d, e, f): (
                String,
                mlua::Value,
                mlua::Value,
                mlua::Value,
                mlua::Value,
                mlua::Value,
                mlua::Value,
            )| {
                let int = |v: &mlua::Value| match v {
                    mlua::Value::Integer(i) => Some(*i),
                    mlua::Value::Number(n) if n.fract() == 0.0 => Some(*n as i64),
                    _ => None,
                };
                let num = |v: &mlua::Value| match v {
                    mlua::Value::Integer(i) => Some(*i as f64),
                    mlua::Value::Number(n) => Some(*n),
                    _ => None,
                };
                if verb == "hold" {
                    let icon = match &a {
                        mlua::Value::String(path) => Some(path.to_str()?.to_owned()),
                        _ => None,
                    };
                    lua.set_app_data(VaultHeldIcon(icon));
                    return Ok(true);
                }
                let intent = match verb.as_str() {
                    "close" => Some(VaultIntent::Close),
                    "deposit" => (|| {
                        let via = match (&e, &f) {
                            (mlua::Value::Nil, mlua::Value::Nil) => None,
                            _ => Some((int(&e)?, u32::try_from(int(&f)?).ok()?)),
                        };
                        Some(VaultIntent::Deposit {
                            bag: int(&a)?,
                            slot: u32::try_from(int(&b)?).ok()?,
                            tab: byte(int(&c))?,
                            vault_slot: byte(int(&d))?,
                            via,
                        })
                    })(),
                    "move" => (|| {
                        Some(VaultIntent::Move {
                            from: (byte(int(&a))?, byte(int(&b))?),
                            to: (byte(int(&c))?, byte(int(&d))?),
                            via: (int(&e)?, u32::try_from(int(&f)?).ok()?),
                        })
                    })(),
                    "withdraw" => (|| {
                        let bag_slot = match (&c, &d) {
                            (mlua::Value::Nil, mlua::Value::Nil) => None,
                            _ => Some((int(&c)?, u32::try_from(int(&d)?).ok()?)),
                        };
                        Some(VaultIntent::Withdraw {
                            tab: byte(int(&a))?,
                            vault_slot: byte(int(&b))?,
                            bag_slot,
                        })
                    })(),
                    "deposit_money" => copper(num(&a)).map(VaultIntent::DepositMoney),
                    "withdraw_money" => copper(num(&a)).map(VaultIntent::WithdrawMoney),
                    "rename" => match (byte(int(&a)), &b, byte(int(&c))) {
                        (Some(tab), mlua::Value::String(name), Some(icon)) => {
                            let name = name.to_str()?.trim().to_owned();
                            (!name.is_empty() && name.len() <= 31)
                                .then_some(VaultIntent::RenameTab { tab, icon, name })
                        }
                        _ => None,
                    },
                    "rights" => (|| {
                        let tab = byte(int(&b)).filter(|t| *t <= 6)?;
                        Some(VaultIntent::SetRights {
                            rank: byte(int(&a)).filter(|r| (1..=9).contains(r))?,
                            tab,
                            state: byte(int(&c))?,
                            items_per_day: u32::try_from(int(&d)?).ok()?,
                            copper_per_day: u32::try_from(int(&e)?).ok()?,
                        })
                    })(),
                    "buy_tab" => Some(VaultIntent::BuyTab),
                    "log" => byte(int(&a))
                        .filter(|t| *t <= 6)
                        .map(VaultIntent::RequestLog),
                    "settings" => Some(VaultIntent::RequestSettings),
                    _ => None,
                };
                let Some(intent) = intent else {
                    return Ok(false);
                };
                super::calls::submit(lua, super::ScriptCall::KeldurnVault(intent))?;
                Ok(true)
            },
        )?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::{ScriptCall, UiScript};

    fn vm() -> UiScript {
        let mut script = UiScript::new().unwrap();
        script.keep_calls();
        script
    }

    #[test]
    fn snapshot_polls_by_generation() {
        let script = vm();
        script.set_vault_snapshot(VaultSnapshot {
            generation: 3,
            open: true,
            money: 12345,
            tabs: vec![VaultTabView {
                name: "Main".into(),
                icon: 0,
                items: vec![VaultItemView {
                    slot: 0,
                    entry: 12210,
                    count: 5,
                }],
            }],
            ranks: Some(vec![RankView {
                rank: 1,
                tabs: [RightsView {
                    state: 3,
                    items_per_day: 10,
                    copper_per_day: 0,
                }; 6],
                money: RightsView {
                    state: 0,
                    items_per_day: 0,
                    copper_per_day: 10_000,
                },
            }]),
            log: Some(LogView {
                tab: 6,
                lines: vec![LogLineView {
                    time: 1_797_188_517,
                    player: "Playerone".into(),
                    kind: 3,
                    copper: 1,
                    ..Default::default()
                }],
            }),
            tab_price: 100_000,
            refusals: vec![RefusalView {
                rank: 1,
                tab: 0,
                rights: RightsView {
                    state: 3,
                    items_per_day: 0,
                    copper_per_day: 0,
                },
                code: 0x0d,
            }],
            notice: None,
        });
        assert!(script
            .eval::<bool>("return KeldurnVaultSnapshot(3) == nil")
            .unwrap());
        assert!(script
            .eval::<bool>(
                "local s = KeldurnVaultSnapshot(2); return s.open and s.money == 12345 \
                 and s.tabs[1].name == 'Main' and s.tabs[1].items[0].entry == 12210 \
                 and s.tabs[1].items[0].count == 5 and s.generation == 3 \
                 and s.tab_price == 100000 and s.ranks[1].tabs[0].state == 3 \
                 and s.ranks[1].tabs[5].items == 10 and s.ranks[1].money.copper == 10000 \
                 and s.log.tab == 6 and s.log.lines[1].player == 'Playerone' \
                 and s.log.lines[1].copper == 1 and s.refusals[1].rank == 1 \
                 and s.refusals[1].code == 13 and s.refusals[1].state == 3"
            )
            .unwrap());
    }

    #[test]
    fn hold_sets_and_clears_the_cursor_icon_without_a_call() {
        let mut script = vm();
        assert_eq!(script.vault_held_icon(), None);
        script
            .run(r"KeldurnVaultAction('hold', 'Interface\\Icons\\INV_Sword_04')")
            .unwrap();
        assert_eq!(
            script.vault_held_icon().as_deref(),
            Some("Interface\\Icons\\INV_Sword_04")
        );
        script.run("KeldurnVaultAction('hold')").unwrap();
        assert_eq!(script.vault_held_icon(), None);
        assert!(script.take_script_calls().is_empty());
    }

    #[test]
    fn actions_become_typed_intents_and_bad_arguments_are_refused() {
        let mut script = vm();
        for good in [
            "KeldurnVaultAction('deposit', 2, 8, 0, 3)",
            "KeldurnVaultAction('deposit', -1, 4, 0, 3, 0, 2)",
            "KeldurnVaultAction('move', 0, 1, 0, 9, 1, 4)",
            "KeldurnVaultAction('withdraw', 0, 3)",
            "KeldurnVaultAction('deposit_money', 150)",
            "KeldurnVaultAction('withdraw_money', 1)",
            "KeldurnVaultAction('rename', 0, ' Main ', 2)",
            "KeldurnVaultAction('rights', 1, 6, 0, 0, 10000)",
            "KeldurnVaultAction('log', 6)",
            "KeldurnVaultAction('settings')",
            "KeldurnVaultAction('buy_tab')",
            "KeldurnVaultAction('close')",
        ] {
            assert!(
                script.eval::<bool>(&format!("return {good}")).unwrap(),
                "{good}"
            );
        }
        for bad in [
            "KeldurnVaultAction('deposit', 2, 8, 0)",
            "KeldurnVaultAction('withdraw', 0, 300)",
            "KeldurnVaultAction('deposit_money', 0)",
            "KeldurnVaultAction('withdraw_money', -5)",
            "KeldurnVaultAction('rename', 0, '   ', 0)",
            "KeldurnVaultAction('rename', 0, 'Main')",
            "KeldurnVaultAction('rights', 0, 1, 3, 10, 0)",
            "KeldurnVaultAction('rights', 1, 7, 3, 10, 0)",
            "KeldurnVaultAction('log', 7)",
            "KeldurnVaultAction('explode')",
        ] {
            assert!(
                !script.eval::<bool>(&format!("return {bad}")).unwrap(),
                "{bad}"
            );
        }
        let calls: Vec<_> = script
            .take_script_calls()
            .into_iter()
            .filter_map(|call| match call {
                ScriptCall::KeldurnVault(intent) => Some(intent),
                _ => None,
            })
            .collect();
        assert_eq!(
            calls,
            vec![
                VaultIntent::Deposit {
                    bag: 2,
                    slot: 8,
                    tab: 0,
                    vault_slot: 3,
                    via: None
                },
                VaultIntent::Deposit {
                    bag: -1,
                    slot: 4,
                    tab: 0,
                    vault_slot: 3,
                    via: Some((0, 2))
                },
                VaultIntent::Move {
                    from: (0, 1),
                    to: (0, 9),
                    via: (1, 4)
                },
                VaultIntent::Withdraw {
                    tab: 0,
                    vault_slot: 3,
                    bag_slot: None
                },
                VaultIntent::DepositMoney(150),
                VaultIntent::WithdrawMoney(1),
                VaultIntent::RenameTab {
                    tab: 0,
                    icon: 2,
                    name: "Main".into()
                },
                VaultIntent::SetRights {
                    rank: 1,
                    tab: 6,
                    state: 0,
                    items_per_day: 0,
                    copper_per_day: 10_000
                },
                VaultIntent::RequestLog(6),
                VaultIntent::RequestSettings,
                VaultIntent::BuyTab,
                VaultIntent::Close,
            ]
        );
    }
}
