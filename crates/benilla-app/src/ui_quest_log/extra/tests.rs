use super::*;
use benilla_protocol::messages::{opcode, parse_server_with_tail, QuestLogSlot};
use bevy::ecs::system::{RunSystemOnce, SystemState};

fn record(slot: u8, quest_id: u32) -> KeldurnExtraQuestRecord {
    KeldurnExtraQuestRecord {
        slot,
        quest: QuestLogSlot {
            quest_id,
            counters: [1, 2, 3, 4],
            state: 0,
            timer: 0,
        },
    }
}

fn snapshot(capacity: u8) -> KeldurnExtraQuestMessage {
    KeldurnExtraQuestMessage::Snapshot {
        capacity,
        records: Box::new(std::array::from_fn(|i| {
            record(20 + i as u8, 1000 + i as u32)
        })),
    }
}

fn started() -> ExtraQuestLog {
    let mut extra = ExtraQuestLog::default();
    extra.begin(7, true, false, false);
    extra
}

#[test]
fn keldurn_extra_snapshot_delta_capacity_mask_and_zero_id_follow_the_documented_policy() {
    let stock = ObjectFields::from_pairs(&[(198, 700), (199, 2), (200, 777)]);
    let stock_before = stock.player_quest_log_window();
    let mut extra = started();
    assert!(extra.apply(&snapshot(40)));
    assert_eq!(extra.view(&stock).len(), 40);
    assert_eq!(extra.view(&stock)[0].quest_id, 700);
    assert_eq!(extra.view(&stock)[20].quest_id, 1000);
    assert_eq!(extra.view(&stock)[39].quest_id, 1019);
    let mut row = record(39, 9000);
    row.quest.counters = [63, 17, 42, 1];
    row.quest.state = 1;
    row.quest.timer = 1_700_000_000;
    let update = KeldurnExtraQuestMessage::Update {
        capacity: 40,
        record: row,
    };
    assert!(extra.apply(&update));
    let view = extra.view(&stock);
    assert_eq!(
        (view[39].counters, view[39].state, view[39].timer),
        ([63, 17, 42, 1], 1, 1_700_000_000)
    );
    assert!(
        !extra.apply(&update),
        "duplicate packets need no second rebuild"
    );
    assert!(extra.apply(&KeldurnExtraQuestMessage::Capacity { capacity: 20 }));
    assert!(extra.view(&stock).get(20).is_none());
    assert!(extra.apply(&KeldurnExtraQuestMessage::Capacity { capacity: 40 }));
    assert_eq!(
        extra.view(&stock)[39].quest_id,
        9000,
        "masking is not a deletion"
    );
    assert!(extra.apply(&KeldurnExtraQuestMessage::Update {
        capacity: 40,
        record: record(39, 0)
    }));
    assert_eq!(extra.view(&stock)[39].quest_id, 0);
    assert!(extra.apply(&snapshot(40)));
    assert_eq!(
        extra.view(&stock)[39].quest_id,
        1019,
        "a snapshot replaces every row"
    );
    assert_eq!(
        stock.player_quest_log_window(),
        stock_before,
        "the original descriptor was not widened or overwritten"
    );
}

fn hello(command: Option<ClientCommand>) {
    assert!(
        matches!(command, Some(ClientCommand::KeldurnExtension { channel:3, kind:1, payload }) if payload == b"questlog40")
    );
}

#[test]
fn keldurn_extra_hello_waits_for_both_prelude_signals_in_either_order_once() {
    for signals in [
        [
            SessionEvent::TutorialFlags(vec![0; 32]),
            SessionEvent::AccountDataMd5([[0; 16]; 8]),
        ],
        [
            SessionEvent::AccountDataMd5([[0; 16]; 8]),
            SessionEvent::TutorialFlags(vec![0; 32]),
        ],
    ] {
        let mut extra = ExtraQuestLog::default();
        assert!(
            extra.note_prelude(&signals[0]).is_none(),
            "a signal before ownership is not carried into a character login"
        );
        extra.begin(7, true, false, false);
        assert!(extra.take_hello().is_none(), "Connected alone is premature");
        assert!(extra.note_prelude(&signals[0]).is_none());
        assert!(
            extra.note_prelude(&signals[0]).is_none(),
            "a duplicate of one signal is not both signals"
        );
        hello(extra.note_prelude(&signals[1]));
        for signal in &signals {
            assert!(extra.note_prelude(signal).is_none());
        }
        extra.begin(7, true, false, true);
        assert!(
            extra.take_hello().is_none(),
            "duplicate Connected must not send twice"
        );
    }
}

#[test]
fn keldurn_extra_hello_uses_cached_tutorial_and_clears_readiness_at_each_login() {
    let md5 = SessionEvent::AccountDataMd5([[0; 16]; 8]);
    let mut extra = ExtraQuestLog::default();
    extra.begin(7, true, false, true);
    assert!(extra.take_hello().is_none());
    hello(extra.note_prelude(&md5));
    assert!(
        !extra.apply(&KeldurnExtraQuestMessage::Capacity { capacity: 20 }),
        "an explicit valid twenty-slot response need not change the view"
    );
    assert_eq!(extra.capacity, 20);
    assert!(extra.apply(&snapshot(40)));
    extra.begin(8, true, false, false);
    assert_eq!(extra.view(&ObjectFields::default()).len(), 20);
    assert!(extra.rows.iter().all(|r| r.quest_id == 0));
    assert!(
        extra.note_prelude(&md5).is_none(),
        "the former character's tutorial latch was reset"
    );
    hello(extra.note_prelude(&SessionEvent::TutorialFlags(vec![0; 32])));
    extra.reset();
    assert!(extra.owner.is_none() && !extra.enabled);
    extra.begin(8, true, false, true);
    assert!(extra.take_hello().is_none());
    hello(extra.note_prelude(&md5));
}

#[test]
fn keldurn_extra_profile_disabled_and_offline_never_queue_a_hello_or_accept_extras() {
    for (profile, offline) in [(false, false), (false, true), (true, true)] {
        let mut extra = ExtraQuestLog::default();
        extra.begin(7, profile, offline, true);
        assert!(extra
            .note_prelude(&SessionEvent::TutorialFlags(vec![0; 32]))
            .is_none());
        assert!(extra
            .note_prelude(&SessionEvent::AccountDataMd5([[0; 16]; 8]))
            .is_none());
        assert!(extra.take_hello().is_none());
        assert!(!extra.apply(&snapshot(40)));
        assert_eq!(extra.capacity, 20);
    }
}

#[test]
fn keldurn_cached_account_readiness_is_payload_free_and_does_not_duplicate_the_hello() {
    let mut extra = ExtraQuestLog::default();
    extra.begin(7, true, false, true);
    hello(extra.note_prelude(&SessionEvent::AccountDataMd5Observed));
    assert!(extra
        .note_prelude(&SessionEvent::AccountDataMd5([[0; 16]; 8]))
        .is_none());
    assert!(extra
        .note_prelude(&SessionEvent::AccountDataMd5Observed)
        .is_none());
    extra.reset();
    extra.begin(8, true, false, false);
    assert!(extra
        .note_prelude(&SessionEvent::AccountDataMd5Observed)
        .is_none());
    hello(extra.note_prelude(&SessionEvent::TutorialFlags(vec![0; 32])));
}

#[test]
fn keldurn_extra_invalid_typed_messages_never_partially_modify_state() {
    let mut extra = started();
    extra.apply(&snapshot(40));
    let before = extra.view(&ObjectFields::default());
    let KeldurnExtraQuestMessage::Snapshot {
        capacity,
        mut records,
    } = snapshot(25)
    else {
        unreachable!()
    };
    records[19].slot = 20;
    assert!(!extra.apply(&KeldurnExtraQuestMessage::Snapshot { capacity, records }));
    assert!(!extra.apply(&KeldurnExtraQuestMessage::Capacity { capacity: 41 }));
    assert!(!extra.apply(&KeldurnExtraQuestMessage::Update {
        capacity: 25,
        record: record(19, 9999)
    }));
    assert_eq!(extra.view(&ObjectFields::default()), before);
}

fn extension(kind: u8, payload: &[u8]) -> SessionEvent {
    let body = [b"KLDN\x01\x03".as_slice(), &[kind], payload].concat();
    let (packet, tail) = parse_server_with_tail(opcode::MSG_LOOKING_FOR_GROUP, &body).unwrap();
    assert_eq!(tail, 0);
    benilla_protocol::decode(packet).pop().unwrap()
}

#[test]
fn keldurn_extra_packet_dispatch_keeps_quests_separate_and_resets_at_each_end_event() {
    let mut world = World::new();
    world.insert_resource(started());
    world.init_resource::<QuestLog>();
    for end in [
        SessionEvent::LoggedOut,
        SessionEvent::Disconnected {
            reason: "local test".into(),
            end: benilla_protocol::SessionEnd::LoggedOut,
        },
        SessionEvent::CharacterLoginFailed { result: 1 },
    ] {
        world
            .resource_mut::<ExtraQuestLog>()
            .begin(7, true, false, false);
        world
            .run_system_once_with(on_extension, extension(103, &[40]))
            .unwrap();
        assert_eq!(world.resource::<ExtraQuestLog>().capacity, 40);
        let count = world.resource::<QuestLog>().events.len();
        world
            .run_system_once_with(on_extension, extension(103, &[40, 0]))
            .unwrap();
        assert_eq!(
            world.resource::<QuestLog>().events.len(),
            count,
            "malformed messages queue nothing"
        );
        world
            .run_system_once_with(on_extension, extension(104, b"future"))
            .unwrap();
        assert_eq!(world.resource::<QuestLog>().events.len(), count);
        assert!(world
            .resource_mut::<ExtraQuestLog>()
            .note_prelude(&SessionEvent::AccountDataMd5Observed)
            .is_none());
        world.run_system_once_with(on_end, end).unwrap();
        assert_eq!(world.resource::<ExtraQuestLog>().capacity, 20);
        assert!(world
            .resource::<ExtraQuestLog>()
            .rows
            .iter()
            .all(|r| r.quest_id == 0));
        let mut extra = world.resource_mut::<ExtraQuestLog>();
        extra.begin(7, true, false, true);
        assert!(
            extra.take_hello().is_none(),
            "end events discarded the former account-data observation"
        );
        extra.reset();
    }
    // Initialization checks every nested Bevy borrow, including the mutable quest cache and
    // the independent read-only overlay used by the live getters.
    let _host = SystemState::<crate::script_calls::HostedVm>::new(&mut world);
}

fn hosted_app() -> (App, crossbeam_channel::Receiver<ClientCommand>, Entity) {
    use crate::net::{Guid, GuidIndex, ObjectStore, SelfGuid, SelfPlayer};
    let mut app = crate::game_plugins::schedule_tests::headless_client_unrun();
    let (tx, rx) = crossbeam_channel::unbounded();
    app.insert_resource(NetCommands(tx));
    app.insert_resource(SelfGuid(Some(7)));
    let world = app.world_mut();
    let actor = world
        .spawn((SelfPlayer, Guid(7), ObjectStore::default()))
        .id();
    world.resource_mut::<GuidIndex>().0.insert(7, actor);
    world.insert_resource(started());
    let mut script = benilla_ui::script::UiScript::new().unwrap();
    script.set_quest_log_player(true);
    script.seed_quest_record(
        1019,
        benilla_ui::script::QuestRecordView {
            title: "Extra quest".into(),
            header: "Local header".into(),
            zone_or_sort: 12,
            level: 1,
            ..Default::default()
        },
    );
    world.insert_non_send_resource(script);
    (app, rx, actor)
}

fn update_payload(slot: u8, quest: u32) -> Vec<u8> {
    [
        vec![40, slot],
        quest.to_le_bytes().to_vec(),
        0u32.to_le_bytes().to_vec(),
        0u32.to_le_bytes().to_vec(),
    ]
    .concat()
}

#[test]
fn keldurn_registered_app_dispatch_uses_the_real_host_and_abandons_slot_thirty_nine() {
    let (mut app, rx, actor) = hosted_app();
    crate::net::handlers::dispatch(
        app.world_mut(),
        vec![extension(102, &update_payload(39, 1019))],
    );
    crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
        let s = s.unwrap();
        assert_eq!(s.eval::<i64>("return GetQuestLogCapacity()").unwrap(), 40);
        assert_eq!(
            s.eval::<String>("return GetQuestLogTitle(2)").unwrap(),
            "Extra quest"
        );
        s.run("SelectQuestLogEntry(2); SetAbandonQuest(); AbandonQuest()")
            .unwrap();
    });
    let sent: Vec<_> = rx
        .try_iter()
        .filter_map(|command| {
            if let ClientCommand::QuestlogRemove { slot } = command {
                Some(slot)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(sent, [39]);
    assert_eq!(
        benilla_protocol::messages::questlog_remove_quest(sent[0]),
        [39]
    );
    assert_eq!(
        app.world().resource::<ExtraQuestLog>().rows[19].quest_id,
        1019,
        "only a server update removes the row"
    );

    // A SelfPlayer entity reused for another actor must not borrow the previous actor's extras.
    app.world_mut()
        .entity_mut(actor)
        .insert(crate::net::Guid(8));
    crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
        let s = s.unwrap();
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
fn keldurn_end_publishes_twenty_slot_fallback_with_either_cache_handler_order() {
    for clear_cache_first in [false, true] {
        let (mut app, _, _) = hosted_app();
        crate::net::handlers::dispatch(
            app.world_mut(),
            vec![extension(102, &update_payload(39, 1019))],
        );
        if clear_cache_first {
            app.world_mut().resource_mut::<QuestLog>().clear_session();
        }
        app.world_mut()
            .run_system_once_with(on_end, SessionEvent::LoggedOut)
            .unwrap();
        if !clear_cache_first {
            app.world_mut().resource_mut::<QuestLog>().clear_session();
        }
        crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
            let s = s.unwrap();
            assert_eq!(s.eval::<i64>("return GetQuestLogCapacity()").unwrap(), 20);
            assert_eq!(
                s.eval::<i64>("local _,n=GetNumQuestLogEntries() return n")
                    .unwrap(),
                0
            );
        });
    }
}

#[test]
fn keldurn_hosted_abandon_rejects_hidden_or_replaced_rows_while_a_template_is_pending() {
    let (mut app, rx, _) = hosted_app();
    crate::net::handlers::dispatch(
        app.world_mut(),
        vec![extension(102, &update_payload(39, 1019))],
    );
    crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
        s.unwrap()
            .run("SelectQuestLogEntry(2); SetAbandonQuest()")
            .unwrap();
    });
    // The uncached quest puts rebuilds on hold while the previously selected row is cached.
    crate::net::handlers::dispatch(
        app.world_mut(),
        vec![extension(102, &update_payload(20, 99999))],
    );
    crate::net::handlers::dispatch(app.world_mut(), vec![extension(103, &[20])]);
    crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
        s.unwrap().run("AbandonQuest()").unwrap();
    });
    assert!(!rx
        .try_iter()
        .any(|c| matches!(c, ClientCommand::QuestlogRemove { .. })));
    crate::net::handlers::dispatch(
        app.world_mut(),
        vec![extension(102, &update_payload(39, 100000))],
    );
    crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
        s.unwrap().run("AbandonQuest()").unwrap();
    });
    assert!(!rx
        .try_iter()
        .any(|c| matches!(c, ClientCommand::QuestlogRemove { .. })));
    crate::net::handlers::dispatch(
        app.world_mut(),
        vec![extension(102, &update_payload(39, 1019))],
    );
    crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
        s.unwrap().run("AbandonQuest()").unwrap();
    });
    assert_eq!(
        rx.try_iter()
            .filter_map(|c| if let ClientCommand::QuestlogRemove { slot } = c {
                Some(slot)
            } else {
                None
            })
            .collect::<Vec<_>>(),
        [39]
    );
}

#[test]
fn keldurn_registered_prelude_handlers_queue_once_and_publish_explicit_server_capacity() {
    for cached_tutorial in [false, true] {
        let (mut app, rx, _) = hosted_app();
        app.world_mut()
            .resource_mut::<ExtraQuestLog>()
            .begin(8, true, false, cached_tutorial);
        // The headless constructor creates no IO worker. First prove the registered offline
        // guard, then model an online session using only hosted_app's local command receiver.
        let md5 = SessionEvent::AccountDataMd5([[0; 16]; 8]);
        crate::net::handlers::dispatch(
            app.world_mut(),
            vec![md5.clone(), SessionEvent::TutorialFlags(vec![0; 32])],
        );
        assert!(!rx
            .try_iter()
            .any(|c| matches!(c, ClientCommand::KeldurnExtension { channel: 3, .. })));
        assert!(app
            .world_mut()
            .remove_resource::<crate::net::NetOffline>()
            .is_some());
        let (events_tx, events_rx) = crossbeam_channel::unbounded();
        drop(events_tx);
        app.insert_resource(crate::net::NetEvents::for_test(events_rx.clone()));
        assert!(
            matches!(
                events_rx.try_recv(),
                Err(crossbeam_channel::TryRecvError::Disconnected)
            ),
            "the fixture's incoming channel has no producer or IO worker"
        );
        // These are the real registered handlers alongside AccountData's independent consumer.
        crate::net::handlers::dispatch(app.world_mut(), vec![md5.clone(), md5.clone()]);
        let mut queued: Vec<_> = rx
            .try_iter()
            .filter(|c| matches!(c, ClientCommand::KeldurnExtension { channel: 3, .. }))
            .collect();
        assert_eq!(queued.len(), usize::from(cached_tutorial));
        crate::net::handlers::dispatch(
            app.world_mut(),
            vec![
                SessionEvent::TutorialFlags(vec![0; 32]),
                SessionEvent::AccountDataMd5Observed,
                md5,
            ],
        );
        queued.extend(
            rx.try_iter()
                .filter(|c| matches!(c, ClientCommand::KeldurnExtension { channel: 3, .. })),
        );
        assert_eq!(queued.len(), 1);
        hello(queued.pop());
        // Restore the live actor's ownership; Connected owns the overlay before object arrival.
        app.world_mut()
            .resource_mut::<ExtraQuestLog>()
            .begin(7, true, false, true);
        crate::net::handlers::dispatch(app.world_mut(), vec![extension(103, &[20])]);
        crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
            assert_eq!(
                s.unwrap()
                    .eval::<i64>("return GetQuestLogCapacity()")
                    .unwrap(),
                20
            );
        });
        crate::net::handlers::dispatch(app.world_mut(), vec![extension(103, &[40])]);
        crate::script_calls::with_hosted_vm(app.world_mut(), |s| {
            assert_eq!(
                s.unwrap()
                    .eval::<i64>("return GetQuestLogCapacity()")
                    .unwrap(),
                40
            );
        });
    }
}
