//! `0x62b1b0`, the start of another unit's cast: what libraries reading the combat log (a target
//! cast bar) key on.

use super::{stems, words, Bench, At, CLEANSE, HOSTILE, LEARN, ME, MOB, UNLOGGED, VANISH};
use crate::ui_chat::combat::PendingCombat;
use crate::ui_chat::ChatEventKind;

fn start(caster: u64, spell_id: u32, cast_time_ms: u32) -> Vec<PendingCombat> {
    Bench::new().lines(|ctx, st, po, log| {
        super::super::super::spell_cast_start(log, ctx, st, po, spell_id, caster, cast_time_ms)
    })
}

/// A creature's cast with a cast time is `SPELLCASTOTHERSTART`, typed on the caster against
/// itself (`0x62b190`): a harmful spell as damage, any other as a buff. No word: its `SELF` side
/// is the player's, which the formatter drops.
#[test]
fn a_creature_cast_start_is_typed_on_the_caster_against_itself() {
    let harmful = start(MOB, HOSTILE, 3000);
    assert_eq!(stems(&harmful), ["SPELLCASTOTHERSTART"]);
    assert_eq!(harmful[0].kind, ChatEventKind::SpellCreatureVsCreatureDamage);
    assert_eq!((harmful[0].subject, harmful[0].object), (MOB, MOB));
    assert_eq!(harmful[0].fills.spell, "Venom");
    assert_eq!(words(&harmful), [None]);
    let helpful = start(MOB, CLEANSE, 1500);
    assert_eq!(helpful[0].kind, ChatEventKind::SpellCreatureVsCreatureBuff);
}

/// An ability (`Attributes & 0x10`) begins to perform.
#[test]
fn an_ability_start_is_a_perform_line() {
    assert_eq!(stems(&start(MOB, VANISH, 1000)), ["SPELLPERFORMOTHERSTART"]);
}

/// Nothing for the player's own cast (`0x62b2a6`), an instant one (`0x62b460`), a learn-spell or
/// `AttributesEx4 & 1` spell, or a caster the client does not hold as a unit.
#[test]
fn the_start_line_skips_self_instant_unlogged_and_unknown_casters() {
    assert!(start(ME, HOSTILE, 3000).is_empty());
    assert!(start(MOB, HOSTILE, 0).is_empty());
    assert!(start(MOB, LEARN, 3000).is_empty());
    assert!(start(MOB, UNLOGGED, 3000).is_empty());
    assert!(start(99, HOSTILE, 3000).is_empty());
}

/// The caster's own class range, strictly inside: a creature 40 yards off writes nothing at the
/// default `CombatLogRangeCreature` of 30.
#[test]
fn the_start_line_needs_the_caster_within_its_class_range() {
    let bench = Bench::new();
    let (me, mob) = (bench.index.0[&ME], bench.index.0[&MOB]);
    let at = |d: f32| {
        At([
            (me, bevy::prelude::Vec3::ZERO),
            (mob, bevy::prelude::Vec3::new(d, 0.0, 0.0)),
        ]
        .into())
    };
    let near = bench
        .run_posed(&at(10.0), |c, s, p, l| {
            super::super::super::spell_cast_start(l, c, s, p, HOSTILE, MOB, 3000)
        })
        .pending_combat();
    assert_eq!(stems(&near), ["SPELLCASTOTHERSTART"]);
    let far = bench
        .run_posed(&at(40.0), |c, s, p, l| {
            super::super::super::spell_cast_start(l, c, s, p, HOSTILE, MOB, 3000)
        })
        .pending_combat();
    assert!(far.is_empty());
}
