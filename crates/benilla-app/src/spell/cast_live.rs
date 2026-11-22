//! Keldurn deviation: the host half of [`benilla_ui::script::keldurn_cast::UnitCastQuery`], the
//! cast a unit is in the middle of as its own `SMSG_SPELL_START` timed it.

use std::time::Instant;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use benilla_ui::script::keldurn_cast::{UnitCast, UnitCastQuery};

use crate::creature_anim::Casting;

/// When a unit's current cast started and is due to end, set beside [`Casting`] by the start
/// packet. Read only while [`Casting`] holds the same spell: a reap or a failure takes that away,
/// so a stale timing is never reported.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct CastTiming {
    pub(crate) spell_id: u32,
    pub(crate) start: Instant,
    pub(crate) end: Instant,
}

/// What `KeldurnUnitCastInfo` reads as it runs.
#[derive(SystemParam)]
pub(crate) struct CastLive<'w, 's> {
    index: Option<Res<'w, crate::net::GuidIndex>>,
    casts: Query<'w, 's, (&'static Casting, &'static CastTiming)>,
    spells: Option<Res<'w, crate::ui_action::Spells>>,
    /// The interface clock's pair the times are mapped through, as the cooldown reads map theirs.
    clock: Option<Res<'w, crate::ui_script::HostClock>>,
}

impl CastLive<'_, '_> {
    fn read(&self, guid: u64) -> Option<UnitCast> {
        let entity = *self.index.as_deref()?.0.get(&guid)?;
        let (casting, timing) = self.casts.get(entity).ok()?;
        let clock = &self.clock.as_deref()?.0;
        let display = self.spells.as_deref()?.catalog.get(casting.spell_id)?;
        cast_of(casting, timing, Instant::now(), clock.anchor, clock.ui_now).map(|(start, end)| {
            UnitCast {
                spell_id: casting.spell_id,
                name: display.name.clone(),
                icon: display.icon.clone(),
                start,
                end,
            }
        })
    }
}

/// The cast's start and end on the interface clock, `ui_now` being that clock at `anchor`; `None`
/// once it is due or when the timing belongs to another spell.
fn cast_of(
    casting: &Casting,
    timing: &CastTiming,
    now: Instant,
    anchor: Instant,
    ui_now: f64,
) -> Option<(f64, f64)> {
    if casting.spell_id != timing.spell_id || now >= timing.end {
        return None;
    }
    let ui = |t: Instant| match t.checked_duration_since(anchor) {
        Some(after) => ui_now + after.as_secs_f64(),
        None => ui_now - anchor.duration_since(t).as_secs_f64(),
    };
    Some((ui(timing.start), ui(timing.end)))
}

impl crate::script_calls::live::LiveFamily for CastLive<'_, '_> {
    fn answer(&mut self, ask: &mut benilla_ui::script::live::LiveAsk<'_>) -> bool {
        ask.answer(|q: &UnitCastQuery| self.read(q.0))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn timing(spell_id: u32, start: Instant, ms: u64) -> CastTiming {
        CastTiming {
            spell_id,
            start,
            end: start + Duration::from_millis(ms),
        }
    }

    /// The times land on the interface clock through its anchor pair, before or after it.
    #[test]
    fn a_cast_maps_onto_the_interface_clock() {
        let anchor = Instant::now();
        let start = anchor - Duration::from_millis(500);
        let casting = Casting {
            spell_id: 20792,
            until: None,
        };
        let (s, e) = cast_of(&casting, &timing(20792, start, 3000), anchor, anchor, 100.0).unwrap();
        assert!((s - 99.5).abs() < 1e-6, "{s}");
        assert!((e - 102.5).abs() < 1e-6, "{e}");
    }

    /// Nothing once the cast is due, nor for a timing left by an earlier spell.
    #[test]
    fn a_due_or_stale_cast_reads_nothing() {
        let anchor = Instant::now();
        let casting = Casting {
            spell_id: 20792,
            until: None,
        };
        let due = timing(20792, anchor - Duration::from_secs(4), 3000);
        assert!(cast_of(&casting, &due, anchor, anchor, 0.0).is_none());
        let stale = timing(133, anchor, 3000);
        assert!(cast_of(&casting, &stale, anchor, anchor, 0.0).is_none());
    }
}
