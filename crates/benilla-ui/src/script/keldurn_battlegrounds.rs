//! VM data and typed queue actions for the Keldurn Finder battleground tab.

use std::cell::Cell;

use mlua::Lua;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BattlegroundIntent {
    Join { id: u8, group: bool },
    Leave(u8),
}

pub struct BattlegroundRow {
    pub id: u8,
    pub name: String,
    pub min_level: u8,
    pub max_level: u8,
    pub alliance: u8,
    pub horde: u8,
    pub running: u8,
    pub queue_status: u32,
    pub waited_seconds: u32,
    pub can_join: bool,
    pub can_leave: bool,
}

#[derive(Default)]
pub struct BattlegroundSnapshot {
    pub available: bool,
    pub leader: bool,
    pub rows: Vec<BattlegroundRow>,
    pub hour_state: u8,
    pub hour_seconds: u32,
    pub notice: Option<&'static str>,
}

#[derive(Default)]
struct WatchingBattlegrounds(Cell<bool>);

impl super::UiScript {
    pub fn set_battleground_snapshot(&self, snapshot: BattlegroundSnapshot) {
        self.lua().set_app_data(snapshot);
    }

    pub fn watching_battlegrounds(&self) -> bool {
        self.lua()
            .app_data_ref::<WatchingBattlegrounds>()
            .is_some_and(|watching| watching.0.get())
    }
}

pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
    lua.set_app_data(BattlegroundSnapshot::default());
    lua.set_app_data(WatchingBattlegrounds::default());
    lua.globals().set(
        "KeldurnBattlegroundSnapshot",
        lua.create_function(|lua, ()| {
            let snapshot = lua
                .app_data_ref::<BattlegroundSnapshot>()
                .expect("BG snapshot");
            let table = lua.create_table()?;
            table.set("available", snapshot.available)?;
            table.set("leader", snapshot.leader)?;
            table.set("hour_state", snapshot.hour_state)?;
            table.set("hour_seconds", snapshot.hour_seconds)?;
            table.set("notice", snapshot.notice)?;
            let rows = lua.create_table()?;
            for (index, row) in snapshot.rows.iter().enumerate() {
                let entry = lua.create_table()?;
                entry.set("id", row.id)?;
                entry.set("name", row.name.as_str())?;
                entry.set("min_level", row.min_level)?;
                entry.set("max_level", row.max_level)?;
                entry.set("alliance", row.alliance)?;
                entry.set("horde", row.horde)?;
                entry.set("running", row.running)?;
                entry.set("queue_status", row.queue_status)?;
                entry.set("waited_seconds", row.waited_seconds)?;
                entry.set("can_join", row.can_join)?;
                entry.set("can_leave", row.can_leave)?;
                rows.raw_set(index + 1, entry)?;
            }
            table.set("rows", rows)?;
            Ok(table)
        })?,
    )?;
    lua.globals().set(
        "KeldurnBattlegroundAction",
        lua.create_function(|lua, (action, id): (String, u8)| {
            if action == "watch" {
                lua.app_data_ref::<WatchingBattlegrounds>()
                    .expect("BG view state")
                    .0
                    .set(id != 0);
                return Ok(());
            }
            let intent = match action.as_str() {
                "join" => BattlegroundIntent::Join { id, group: false },
                "group" => BattlegroundIntent::Join { id, group: true },
                "leave" => BattlegroundIntent::Leave(id),
                _ => return Ok(()),
            };
            super::calls::submit(lua, super::ScriptCall::KeldurnBattleground(intent))?;
            Ok(())
        })?,
    )
}
