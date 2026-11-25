//! Keldurn deviation: `GetQuestID()`, the quest id of the questgiver panel open now, a detail,
//! progress or reward panel, and nil for a greeting or with the window closed. 1.12 has no such
//! read: its panel getters answer the title and the texts (`GetTitleText`, `0x501a20`) but never
//! the id the panel's packet carried, which an addon needs to look a quest up in its own data
//! (`KeldurnNarrator`'s voice-over by quest id). Named as the later clients name the same read,
//! which answers the same shape there.
//!
//! `KeldurnGetQuestLogID(index)` is the quest log's counterpart: the quest id of the row
//! `GetQuestLogTitle(index)` describes, nil for a header, an index out of range or a non-number.
//! 1.12's log getters answer the title and level only, so an addon cannot key its data by the
//! quest a log row shows (`KeldurnNarrator`'s "read again" button).
//!
//! `KeldurnGetCompletedQuestIds([name])` answers the quests the Keldurn account server has on
//! record as turned in by a character of the signed-in account: an array of quest ids, nil when
//! the launcher passed no history for that name. The launcher reads it from the `/api/play`
//! admission's `quest_history` and hands it over in [`HISTORY_ENV`]. The official Keldurn client
//! has the same read under the same name. 1.12 keeps no such record on the client, so an addon
//! (Questie) only knows the turn-ins it saw itself, on that machine.
//!
//! `KeldurnGetQuestInfo(id)` answers a quest's title, level and objectives text (expanded for the
//! player, as `GetQuestLogQuestText` expands it) from the quest cache by id; a quest the cache
//! lacks reads nil and is asked of the server (`CMSG_QUEST_QUERY`), so a later call finds it.
//! 1.12 reads the quest cache only through the log's rows.

use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Lua, Value};

use super::live::{ask, LiveQuery};

/// The open panel's quest id, as of the call: the host answers `None` for a greeting, for a
/// closed window and for id 0.
pub struct QuestIdQuery;

impl LiveQuery for QuestIdQuery {
    type Answer = u32;
}

/// The environment variable the launcher puts the account's quest history in:
/// `Name=id,id,...;Name=id,...`, one entry per character.
pub const HISTORY_ENV: &str = "KELDURN_QUEST_HISTORY";

/// [`HISTORY_ENV`]'s text by lowercased character name. An entry without `=`, an empty name or
/// an id that is not a number is skipped.
pub fn parse_history(text: &str) -> HashMap<String, Vec<u32>> {
    let mut out = HashMap::new();
    for entry in text.split(';') {
        let Some((name, ids)) = entry.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let ids: Vec<u32> = ids
            .split(',')
            .filter_map(|id| id.trim().parse().ok())
            .collect();
        out.insert(name.to_lowercase(), ids);
    }
    out
}

/// Register `GetQuestID`, `KeldurnGetQuestLogID`, `KeldurnGetQuestInfo` and
/// `KeldurnGetCompletedQuestIds` over the history in [`HISTORY_ENV`].
pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
    let history = std::env::var(HISTORY_ENV)
        .map(|text| parse_history(&text))
        .unwrap_or_default();
    install_history(lua, history)?;
    lua.globals().set(
        "KeldurnGetQuestInfo",
        // A held record answers three values; a miss asks the server and answers nil.
        lua.create_function(|lua, id: Value| {
            let Some(id) = super::binding_abi::is_number(lua, id)
                .filter(|n| *n >= 1.0 && *n <= f64::from(u32::MAX))
                .map(|n| n.trunc() as u32)
            else {
                return Ok((Value::Nil, Value::Nil, Value::Nil));
            };
            let held = {
                let model = lua.app_data_ref::<super::Model>().expect("model app_data");
                model
                    .quest_store
                    .records
                    .get(&id)
                    .map(|r| (r.title.clone(), r.level, r.objectives_text.clone()))
            };
            let Some((title, level, objectives)) = held else {
                super::calls::ask(lua, super::RecordAsk::QuestRecord(id))?;
                return Ok((Value::Nil, Value::Nil, Value::Nil));
            };
            let (_, objectives) = super::quest_live::text(lua, "", &objectives);
            Ok((
                Value::String(lua.create_string(&title)?),
                Value::Number(f64::from(level)),
                Value::String(lua.create_string(&objectives)?),
            ))
        })?,
    )?;
    lua.globals().set(
        "KeldurnGetQuestLogID",
        // The index truncates as `GetQuestLogTitle`'s does; anything else reads as no row.
        lua.create_function(|lua, index: Value| {
            let row = super::binding_abi::is_number(lua, index)
                .filter(|n| *n >= 1.0 && n.is_finite())
                .map(|n| n.trunc() as usize);
            let model = lua.app_data_ref::<super::Model>().expect("model app_data");
            Ok(match row.and_then(|n| model.quest_log_id(n)) {
                Some(id) => Value::Number(f64::from(id)),
                None => Value::Nil,
            })
        })?,
    )?;
    lua.globals().set(
        "GetQuestID",
        // Reads no argument. No host to ask (a harness) is no panel.
        lua.create_function(|lua, ()| {
            Ok(match ask(lua, &QuestIdQuery).filter(|&id| id != 0) {
                Some(id) => Value::Number(f64::from(id)),
                None => Value::Nil,
            })
        })?,
    )
}

/// Register `KeldurnGetCompletedQuestIds` over `history` (lowercased names, as
/// [`parse_history`] keys them). With no name it reads `UnitName("player")`.
pub(super) fn install_history(lua: &Lua, history: HashMap<String, Vec<u32>>) -> mlua::Result<()> {
    let history = Rc::new(history);
    lua.globals().set(
        "KeldurnGetCompletedQuestIds",
        lua.create_function(move |lua, name: Option<String>| {
            let name = match name {
                Some(name) => Some(name),
                None => lua
                    .globals()
                    .get::<mlua::Function>("UnitName")
                    .and_then(|f| f.call::<Option<String>>("player"))
                    .ok()
                    .flatten(),
            };
            let Some(ids) = name.and_then(|n| history.get(&n.to_lowercase())) else {
                return Ok(Value::Nil);
            };
            let t = lua.create_table()?;
            for (i, id) in ids.iter().enumerate() {
                t.raw_set(i + 1, f64::from(*id))?;
            }
            Ok(Value::Table(t))
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::QuestIdQuery;
    use crate::script::live::LiveAsk;
    use crate::script::{CallHost, CallTail, ScriptCall, UiScript};

    /// A host whose open panel carries `0`, `None` standing for a greeting or a closed window.
    struct Host(Option<u32>);

    impl CallHost for Host {
        fn apply(&mut self, _: &mut UiScript, _: ScriptCall) -> Option<CallTail> {
            None
        }

        fn read_live(&mut self, ask: &mut LiveAsk<'_>) -> bool {
            let id = self.0;
            ask.answer(|_: &QuestIdQuery| id)
        }
    }

    /// The id as a number while a quest panel is open, nil for none or id 0, and nil with no host
    /// to ask; one value either way, and an extra argument is ignored.
    #[test]
    fn get_quest_id_reads_the_open_panel() {
        let mut s = UiScript::new().unwrap();
        let read = |s: &mut UiScript, open: Option<u32>| -> (String, usize) {
            s.hosted(&mut Host(open), |s| {
                let text = s
                    .eval::<String>("return tostring(GetQuestID(5)) .. ' ' .. type(GetQuestID())")
                    .unwrap();
                (text, s.arity("GetQuestID()").unwrap())
            })
        };
        assert_eq!(read(&mut s, Some(783)), ("783 number".into(), 1));
        assert_eq!(read(&mut s, None), ("nil nil".into(), 1));
        assert_eq!(read(&mut s, Some(0)), ("nil nil".into(), 1));
        assert_eq!(
            s.eval::<Option<f64>>("return GetQuestID()").unwrap(),
            None,
            "no host lent"
        );
    }

    /// Entries keyed by lowercased name; malformed entries and ids are skipped.
    #[test]
    fn history_text_parses_per_character() {
        let h = super::parse_history("Fusionfox=5,12, 13;Broken;=1;Other=x,7;");
        assert_eq!(h.len(), 2);
        assert_eq!(h["fusionfox"], vec![5, 12, 13]);
        assert_eq!(h["other"], vec![7]);
        assert!(super::parse_history("").is_empty());
    }

    /// The player's own list by default, any name by argument (case aside), nil for a name the
    /// history lacks.
    #[test]
    fn completed_quest_ids_answer_the_named_character() {
        let s = UiScript::new().unwrap();
        super::install_history(&s.lua, super::parse_history("Fusionfox=1701,1712,5")).unwrap();
        s.run(r#"UnitName = function(unit) if unit == "player" then return "Fusionfox" end end"#)
            .unwrap();
        assert_eq!(
            s.eval::<String>(
                "local t = KeldurnGetCompletedQuestIds() \
                 return table.getn(t) .. ' ' .. t[1] .. ' ' .. t[3]"
            )
            .unwrap(),
            "3 1701 5"
        );
        assert_eq!(
            s.eval::<f64>("return KeldurnGetCompletedQuestIds('fusionFOX')[2]")
                .unwrap(),
            1712.0
        );
        assert_eq!(
            s.eval::<String>("return type(KeldurnGetCompletedQuestIds('Dalahan'))")
                .unwrap(),
            "nil"
        );
    }

    /// A held record answers its title, level and objectives; a miss and a non-number read nil.
    #[test]
    fn quest_info_reads_the_quest_cache() {
        let mut s = UiScript::new().unwrap();
        let mut record = crate::script::quest_log::fixture::record("Fire Hardened Mail", 20, 0, "");
        record.objectives_text = "Bring the armor.".into();
        s.seed_quest_record(1701, record);
        assert_eq!(
            s.eval::<String>(
                "local t, l, o = KeldurnGetQuestInfo(1701) return t .. '|' .. l .. '|' .. o"
            )
            .unwrap(),
            "Fire Hardened Mail|20|Bring the armor."
        );
        assert_eq!(
            s.eval::<String>(
                "return type(KeldurnGetQuestInfo(1702)) .. type(KeldurnGetQuestInfo('x'))"
            )
            .unwrap(),
            "nilnil"
        );
    }
}
