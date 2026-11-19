//! Synthetic quest records exercise the normal Lua log, including physical slots 20..39.

use super::*;
use crate::script::live::LiveAsk;
use crate::script::{
    CallHost, CallTail, QuestCall, QuestSlots, ScriptCall, UiScript, UnifiedQuestSlots,
};

fn view(capacity: u8) -> QuestLogSlotsView {
    let slot = |i: usize| QuestSlotView {
        quest_id: i as u32 + 1000,
        ..Default::default()
    };
    QuestLogSlotsView::extended(
        std::array::from_fn(slot),
        std::array::from_fn(|i| slot(i + 20)),
        capacity,
    )
    .unwrap()
}

fn log(capacity: u8) -> UiScript {
    let mut s = UiScript::new().unwrap();
    s.set_quest_log_player(true);
    s.run("QUEST_OBJECTS_FOUND = '%s: %d/%d'").unwrap();
    for i in 0..40 {
        s.seed_quest_record(
            i + 1000,
            QuestRecordView {
                title: format!("Quest {:02}", i + 1),
                level: 1,
                zone_or_sort: 12,
                header: "Local header".into(),
                ..Default::default()
            },
        );
    }
    s.set_unified_quest_slots(view(capacity));
    s.quest_log_changed();
    s
}

#[test]
fn keldurn_unified_log_counts_folds_and_preserves_selected_quest_after_a_slot_leaves() {
    let mut s = log(40);
    assert_eq!(
        s.eval::<(i64, i64)>("return GetNumQuestLogEntries()")
            .unwrap(),
        (41, 40)
    );
    assert_eq!(s.eval::<i64>("return GetQuestLogCapacity()").unwrap(), 40);
    assert_eq!(
        s.eval::<i64>("return BenillaQuestLogCapacity()").unwrap(),
        40
    );
    s.run("SelectQuestLogEntry(22)").unwrap();
    assert_eq!(
        s.eval::<String>("return GetQuestLogTitle(GetQuestLogSelection())")
            .unwrap(),
        "Quest 21"
    );
    let mut slots = view(40);
    slots[0] = Default::default();
    s.set_unified_quest_slots(slots);
    s.quest_log_changed();
    assert_eq!(s.eval::<i64>("return GetQuestLogSelection()").unwrap(), 21);
    assert_eq!(
        s.eval::<String>("return GetQuestLogTitle(GetQuestLogSelection())")
            .unwrap(),
        "Quest 21"
    );
    s.run("CollapseQuestHeader(1)").unwrap();
    assert_eq!(
        s.eval::<(i64, i64)>("return GetNumQuestLogEntries()")
            .unwrap(),
        (1, 39)
    );
    s.run("ExpandQuestHeader(1)").unwrap();
    assert_eq!(s.eval::<i64>("return GetQuestLogSelection()").unwrap(), 21);
    s.set_unified_quest_slots(view(20));
    s.quest_log_changed();
    assert_eq!(
        s.eval::<(i64, i64)>("return GetNumQuestLogEntries()")
            .unwrap(),
        (21, 20)
    );
    assert_eq!(s.eval::<i64>("return GetQuestLogCapacity()").unwrap(), 20);
}

#[test]
fn keldurn_extra_objectives_timers_and_abandon_use_the_physical_extra_slot() {
    let mut s = log(40);
    let mut record = QuestRecordView {
        title: "Quest 21".into(),
        level: 1,
        zone_or_sort: 12,
        header: "Local header".into(),
        ..Default::default()
    };
    record.objectives[0] = QuestObjectiveView {
        creature_or_go: 17,
        required_count: 3,
        text: "Local objective".into(),
        ..Default::default()
    };
    s.seed_quest_record(1020, record);
    let mut slots = view(40);
    slots[20].counters[0] = 2;
    slots[20].timer = 2000;
    s.set_server_unix_time(1500.0);
    s.set_unified_quest_slots(slots);
    s.quest_log_changed();
    s.run("SelectQuestLogEntry(22)").unwrap();
    assert_eq!(s.eval::<i64>("return GetQuestLogTimeLeft()").unwrap(), 499);
    assert_eq!(
        s.eval::<i64>("return GetQuestIndexForTimer(1)").unwrap(),
        22
    );
    assert_eq!(
        s.eval::<String>("return (GetQuestLogLeaderBoard(1, 22))")
            .unwrap(),
        "Local objective: 2/3"
    );
    assert_eq!(
        s.eval::<Option<i64>>("local _,_,_,_,_,c = GetQuestLogTitle(22) return c")
            .unwrap(),
        None
    );
    slots[20].counters[0] = 3;
    s.set_unified_quest_slots(slots);
    s.quest_log_changed();
    assert_eq!(
        s.eval::<Option<i64>>("local _,_,_,_,_,c = GetQuestLogTitle(22) return c")
            .unwrap(),
        Some(1)
    );
    s.keep_calls();
    s.run("SelectQuestLogEntry(22); SetAbandonQuest(); AbandonQuest()")
        .unwrap();
    assert_eq!(s.take_quest_calls(), [QuestCall::Abandon(20)]);
    slots[20].state = SLOT_FAILED;
    s.set_unified_quest_slots(slots);
    s.quest_log_changed();
    assert_eq!(
        s.eval::<Option<i64>>("local _,_,_,_,_,c = GetQuestLogTitle(22) return c")
            .unwrap(),
        Some(-1)
    );
    assert_eq!(s.eval::<i64>("return getn({GetQuestTimers()})").unwrap(), 0);
}

#[test]
fn keldurn_self_quest_membership_includes_extras_without_extending_other_units() {
    let mut s = log(40);
    s.set_party(crate::script::PartyState {
        own_guid: 1,
        ..Default::default()
    });
    let player = crate::script::UnitState {
        exists: true,
        has_object: true,
        is_player: true,
        guid: 1,
        ..Default::default()
    };
    s.set_unit("player", Some(player.clone()));
    s.set_unit("target", Some(player));
    assert_eq!(
        s.eval::<Option<i64>>("return IsUnitOnQuest(22, 'player')")
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        s.eval::<Option<i64>>("return IsUnitOnQuest(22, 'target')")
            .unwrap(),
        Some(1)
    );
    s.set_unit(
        "target",
        Some(crate::script::UnitState {
            exists: true,
            has_object: true,
            is_player: true,
            guid: 2,
            ..Default::default()
        }),
    );
    assert_eq!(
        s.eval::<Option<i64>>("return IsUnitOnQuest(22, 'target')")
            .unwrap(),
        None
    );
}

#[derive(Default)]
struct Provider {
    unified: Option<QuestLogSlotsView>,
    legacy: Option<[QuestSlotView; QUEST_LOG_SLOTS]>,
}

impl CallHost for Provider {
    fn apply(&mut self, _: &mut UiScript, _: ScriptCall) -> Option<CallTail> {
        None
    }
    fn read_live(&mut self, ask: &mut LiveAsk<'_>) -> bool {
        ask.answer(|_: &UnifiedQuestSlots| self.unified) || ask.answer(|_: &QuestSlots| self.legacy)
    }
}

#[test]
fn keldurn_live_view_prefers_negotiation_and_falls_back_to_the_legacy_twenty_slot_provider() {
    let mut s = log(20);
    let mut provider = Provider {
        unified: Some(view(40)),
        legacy: Some([Default::default(); 20]),
    };
    s.hosted(&mut provider, |s| {
        s.quest_log_changed();
        assert_eq!(s.eval::<i64>("return GetQuestLogCapacity()").unwrap(), 40);
        assert_eq!(
            s.eval::<i64>("local _,n=GetNumQuestLogEntries() return n")
                .unwrap(),
            40
        );
    });
    provider.unified = None;
    s.hosted(&mut provider, |s| {
        s.quest_log_changed();
        assert_eq!(s.eval::<i64>("return GetQuestLogCapacity()").unwrap(), 20);
        assert_eq!(
            s.eval::<i64>("local _,n=GetNumQuestLogEntries() return n")
                .unwrap(),
            0
        );
    });
}

#[test]
fn keldurn_abandon_never_uses_a_hidden_or_replaced_cached_extra_row() {
    let mut s = log(40);
    s.keep_calls();
    s.run("SelectQuestLogEntry(41); SetAbandonQuest()").unwrap();
    let mut slots = view(40);
    slots[0].quest_id = 99999; // A missing template keeps subsequent rebuilds pending.
    s.set_unified_quest_slots(slots);
    s.quest_log_changed();
    assert!(s.model_ref().quest_store.pending > 0);
    s.set_unified_quest_slots(
        QuestLogSlotsView::extended(slots.stock(), std::array::from_fn(|i| slots[20 + i]), 20)
            .unwrap(),
    );
    s.quest_log_changed();
    s.run("AbandonQuest()").unwrap();
    assert!(
        s.take_quest_calls().is_empty(),
        "capacity shrink hides the marked slot"
    );
    assert_eq!(
        s.eval::<String>("return GetAbandonQuestName()").unwrap(),
        "Quest 40"
    );
    slots[39].quest_id = 100000;
    s.set_unified_quest_slots(slots);
    s.quest_log_changed();
    s.run("AbandonQuest()").unwrap();
    assert!(
        s.take_quest_calls().is_empty(),
        "cached slot now belongs to another quest"
    );
    slots[39].quest_id = 1039;
    s.set_unified_quest_slots(slots);
    s.run("AbandonQuest()").unwrap();
    assert_eq!(
        s.take_quest_calls(),
        [QuestCall::Abandon(39)],
        "a miss retained the mark for a safe retry"
    );
}
