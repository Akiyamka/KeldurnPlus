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

use mlua::{Lua, Value};

use super::live::{ask, LiveQuery};

/// The open panel's quest id, as of the call: the host answers `None` for a greeting, for a
/// closed window and for id 0.
pub struct QuestIdQuery;

impl LiveQuery for QuestIdQuery {
    type Answer = u32;
}

/// Register `GetQuestID` and `KeldurnGetQuestLogID`.
pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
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
}
