//! Keldurn deviation: `KeldurnUnitCastInfo(unit)`, the cast a unit is in the middle of, from its
//! own `SMSG_SPELL_START` (by guid, with the packet's cast time). 1.12 has no such read: its
//! combat log line (`SPELLCASTOTHERSTART`) names the caster only, so a cast bar built on it cannot
//! tell apart two units of one name, and never learns of a pushback or an interrupt. Returned in
//! the shape of the later clients' `UnitCastingInfo`: name, rank text, display name, texture,
//! start and end in `GetTime()` milliseconds, trade-skill flag; nothing for no cast. Not named
//! `UnitCastingInfo`, so addons that probe for that global keep their 1.12 paths.

use mlua::{IntoLuaMulti, Lua, MultiValue, Value};

use super::live::{ask, LiveQuery};

/// The cast of the unit held under this guid, as of the call.
pub struct UnitCastQuery(pub u64);

/// A unit's cast in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitCast {
    pub spell_id: u32,
    pub name: String,
    pub icon: Option<String>,
    /// Start and end on the `GetTime()` clock, in seconds.
    pub start: f64,
    pub end: f64,
}

impl LiveQuery for UnitCastQuery {
    type Answer = UnitCast;
}

pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
    lua.globals().set(
        "KeldurnUnitCastInfo",
        lua.create_function(|lua, token: Value| {
            let Value::String(token) = token else {
                return Ok(MultiValue::new());
            };
            let token = token.to_str()?.to_string();
            let guid = {
                let model = lua.app_data_ref::<super::Model>().expect("model app_data");
                super::unit::view_held(lua, &model, &token).map(|u| u.guid)
            };
            let Some(guid) = guid.filter(|&g| g != 0) else {
                return Ok(MultiValue::new());
            };
            let Some(cast) = ask(lua, &UnitCastQuery(guid)) else {
                return Ok(MultiValue::new());
            };
            (
                cast.name.clone(),
                "",
                cast.name,
                cast.icon,
                (cast.start * 1000.0).round(),
                (cast.end * 1000.0).round(),
                Value::Nil,
            )
                .into_lua_multi(lua)
        })?,
    )
}
