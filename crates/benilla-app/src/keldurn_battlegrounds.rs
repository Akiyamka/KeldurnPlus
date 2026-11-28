//! Session state for the Keldurn battleground finder. Stock battlefield packets
//! still own queue slots and the invitation to enter a match.

use std::time::{Duration, Instant};

use benilla_protocol::messages::keldurn::battlegrounds::{
    self, Battleground, Message, QueueCounts, Request, CHANNEL,
};
use benilla_protocol::{SessionEvent, SessionEventKind};
use benilla_ui::script::keldurn_battlegrounds::{
    BattlegroundIntent, BattlegroundRow, BattlegroundSnapshot,
};
use benilla_ui::script::UiScript;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::net::{ClientCommand, NetCommands, NetHandlerApp, NetOffline, SelfGuid};
use crate::ui_dialog_verbs::BattlefieldQueue;
use crate::ui_party::GroupState;

const DISCOVERY_INTERVAL: Duration = Duration::from_secs(15);
const SUBSCRIBE_INTERVAL: Duration = Duration::from_secs(6);
const ACTION_INTERVAL: Duration = Duration::from_secs(3);
const PENDING_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct BattlegroundFinderPlugin;

impl Plugin for BattlegroundFinderPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BattlegroundState>()
            .net_handler(SessionEventKind::Connected, on_connected)
            .net_handler(SessionEventKind::LoggedOut, on_end)
            .net_handler(SessionEventKind::Disconnected, on_end)
            .net_handler(SessionEventKind::CharacterLoginFailed, on_end)
            .net_handler(SessionEventKind::KeldurnExtension, on_extension)
            .add_systems(
                Update,
                update_battleground_finder.in_set(crate::ui_script::UiFeed),
            );
    }
}

#[derive(Clone, Copy)]
struct Pending {
    bg: Battleground,
    joining: bool,
    at: Instant,
}

#[derive(Resource, Default)]
struct BattlegroundState {
    enabled: bool,
    available: bool,
    discovery_attempts: u8,
    last_discovery: Option<Instant>,
    subscribed: bool,
    last_subscription: Option<Instant>,
    rows: Vec<QueueCounts>,
    hour: Option<(u8, u32, Instant)>,
    last_join: Option<Instant>,
    last_leave: Option<Instant>,
    pending: Vec<Pending>,
    notice: Option<(&'static str, Instant)>,
}

fn ready(last: Option<Instant>, interval: Duration, now: Instant) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= interval)
}

fn send(net: &NetCommands, request: Request) -> bool {
    let (kind, payload) = request.encode();
    net.0
        .send(ClientCommand::KeldurnExtension {
            channel: CHANNEL,
            kind,
            payload,
        })
        .is_ok()
}

fn on_connected(
    In(event): In<SessionEvent>,
    mut state: ResMut<BattlegroundState>,
    offline: Option<Res<NetOffline>>,
) {
    if matches!(event, SessionEvent::Connected { .. }) {
        *state = BattlegroundState {
            enabled: std::env::var("KELDURN_EXTENSIONS").as_deref() == Ok("1")
                && offline.is_none()
                && !crate::run_mode::keldurn_offline(),
            ..Default::default()
        };
    }
}

fn on_end(In(event): In<SessionEvent>, mut state: ResMut<BattlegroundState>) {
    if matches!(
        event,
        SessionEvent::LoggedOut
            | SessionEvent::Disconnected { .. }
            | SessionEvent::CharacterLoginFailed { .. }
    ) {
        *state = BattlegroundState::default();
    }
}

fn on_extension(In(event): In<SessionEvent>, mut state: ResMut<BattlegroundState>) {
    let SessionEvent::KeldurnExtension(extension) = event else {
        return;
    };
    if !state.enabled || state.discovery_attempts == 0 {
        return;
    }
    if let Some(envelope) = extension.envelope().filter(|e| e.channel == CHANNEL) {
        if let Some(message) = battlegrounds::decode(envelope.kind, envelope.payload) {
            state.apply(message, Instant::now());
        }
    }
}

fn queue_slot(
    queue: &BattlefieldQueue,
    bg: Battleground,
) -> Option<&(benilla_protocol::messages::BattlefieldStatus, Instant)> {
    queue
        .slots()
        .iter()
        .flatten()
        .find(|(slot, _)| slot.map_id == bg.map_id() && slot.status != 0)
}

fn in_match(queue: &BattlefieldQueue) -> bool {
    queue
        .slots()
        .iter()
        .flatten()
        .any(|(slot, _)| slot.status == 3)
}

fn is_group_leader(group: &GroupState, me: &SelfGuid) -> bool {
    group.in_group && !group.members.is_empty() && me.0 == Some(group.leader)
}

impl BattlegroundState {
    fn watch(&mut self, watching: bool, net: &NetCommands, now: Instant) {
        if !self.enabled {
            return;
        }
        if !self.available {
            if self.discovery_attempts < 3 && ready(self.last_discovery, DISCOVERY_INTERVAL, now) {
                // The realm only sends counts to subscribed sessions, including during discovery.
                self.discovery_attempts += 1;
                self.last_discovery = Some(now);
                if send(net, Request::Hello) && send(net, Request::Subscribe(true)) {
                    self.subscribed = true;
                    self.last_subscription = Some(now);
                }
            }
        } else if self.subscribed != watching
            && ready(self.last_subscription, SUBSCRIBE_INTERVAL, now)
            && send(net, Request::Subscribe(watching))
        {
            self.subscribed = watching;
            self.last_subscription = Some(now);
        }
    }

    fn apply(&mut self, message: Message, now: Instant) {
        match message {
            Message::Counts {
                rows,
                hour_state,
                hour_seconds,
            } => {
                self.available = true;
                self.rows = rows;
                self.hour = Some((hour_state, hour_seconds, now));
            }
            Message::JoinResult(bg, code) if self.available => {
                // Keep successful joins pending until the stock slot confirms the change.
                if !matches!(code, 0 | 8 | 9) {
                    self.pending.retain(|p| p.bg != bg || !p.joining);
                }
                self.notice = Some((join_result(code), now));
            }
            Message::JoinResult(..) => {}
        }
    }

    fn settle(&mut self, queue: &BattlefieldQueue, now: Instant) {
        self.pending.retain(|p| {
            if queue_slot(queue, p.bg).is_some() == p.joining {
                return false;
            }
            if ready(Some(p.at), PENDING_TIMEOUT, now) {
                self.notice = Some(("No queue update arrived. Try again.", now));
                return false;
            }
            true
        });
    }

    fn can_join(&self, row: QueueCounts, queue: &BattlefieldQueue, now: Instant) -> bool {
        !row.disabled()
            && !in_match(queue)
            && queue_slot(queue, row.battleground).is_none()
            && !self.is_pending(row.battleground)
            && ready(self.last_join, ACTION_INTERVAL, now)
    }

    fn can_leave(&self, bg: Battleground, queue: &BattlefieldQueue, now: Instant) -> bool {
        !in_match(queue)
            && queue_slot(queue, bg).is_some_and(|(slot, _)| matches!(slot.status, 1 | 2))
            && !self.is_pending(bg)
            && ready(self.last_leave, ACTION_INTERVAL, now)
    }

    fn is_pending(&self, bg: Battleground) -> bool {
        self.pending.iter().any(|p| p.bg == bg)
    }

    fn snapshot(
        &self,
        watching: bool,
        leader: bool,
        queue: &BattlefieldQueue,
        maps: Option<&benilla_formats::MapCatalog>,
        now: Instant,
    ) -> BattlegroundSnapshot {
        if !self.available || !watching {
            return BattlegroundSnapshot {
                available: self.available,
                ..Default::default()
            };
        }
        let rows = self
            .rows
            .iter()
            .map(|&row| {
                let bg = row.battleground;
                let (queue_status, waited_seconds) =
                    queue_slot(queue, bg).map_or((0, 0), |(slot, at)| {
                        let waited = slot.queued.map_or(0, |(_, ms)| {
                            (now.saturating_duration_since(*at)
                                + Duration::from_millis(u64::from(ms)))
                            .as_secs()
                            .min(u64::from(u32::MAX)) as u32
                        });
                        (slot.status, waited)
                    });
                let name = maps
                    .and_then(|maps| maps.name(bg.map_id()))
                    .unwrap_or(match bg {
                        Battleground::AlteracValley => "Alterac Valley",
                        Battleground::WarsongGulch => "Warsong Gulch",
                        Battleground::ArathiBasin => "Arathi Basin",
                    });
                BattlegroundRow {
                    id: bg as u8,
                    name: name.to_owned(),
                    min_level: row.min_level,
                    max_level: row.max_level,
                    alliance: row.alliance,
                    horde: row.horde,
                    running: row.running,
                    queue_status,
                    waited_seconds,
                    can_join: self.can_join(row, queue, now),
                    can_leave: self.can_leave(bg, queue, now),
                }
            })
            .collect();
        let (hour_state, hour_seconds) = self.hour.map_or((0, 0), |(state, seconds, at)| {
            let elapsed = now.saturating_duration_since(at).as_secs();
            (state, u64::from(seconds).saturating_sub(elapsed) as u32)
        });
        BattlegroundSnapshot {
            available: true,
            leader,
            rows,
            hour_state,
            hour_seconds,
            notice: self
                .notice
                .filter(|&(_, at)| !ready(Some(at), PENDING_TIMEOUT, now))
                .map(|(text, _)| text)
                .or_else(|| (!self.pending.is_empty()).then_some("Waiting for the server…")),
        }
    }

    fn request(
        &mut self,
        intent: BattlegroundIntent,
        leader: bool,
        queue: &BattlefieldQueue,
        net: &NetCommands,
        now: Instant,
    ) {
        if !self.available {
            return;
        }
        self.settle(queue, now);
        let (id, joining) = match intent {
            BattlegroundIntent::Join { id, .. } => (id, true),
            BattlegroundIntent::Leave(id) => (id, false),
        };
        let Some(bg) = Battleground::from_id(id) else {
            return;
        };
        let request = match intent {
            BattlegroundIntent::Join { group, .. } => {
                if group && !leader {
                    self.notice = Some(("Only the group leader can queue the group.", now));
                    return;
                }
                if !self
                    .rows
                    .iter()
                    .any(|&r| r.battleground == bg && self.can_join(r, queue, now))
                {
                    return;
                }
                Request::Join(bg, group)
            }
            BattlegroundIntent::Leave(_) if self.can_leave(bg, queue, now) => Request::Leave(bg),
            BattlegroundIntent::Leave(_) => return,
        };
        if send(net, request) {
            if joining {
                self.last_join = Some(now);
            } else {
                self.last_leave = Some(now);
            }
            self.pending.push(Pending {
                bg,
                joining,
                at: now,
            });
            self.notice = None;
        } else {
            self.notice = Some(("The game connection is unavailable.", now));
        }
    }
}

fn update_battleground_finder(
    mut state: ResMut<BattlegroundState>,
    net: Res<NetCommands>,
    queue: Res<BattlefieldQueue>,
    group: Res<GroupState>,
    me: Res<SelfGuid>,
    maps: Option<Res<benilla_assets::MapCatalogRes>>,
    script: Option<NonSend<UiScript>>,
) {
    let now = Instant::now();
    let watching = script
        .as_ref()
        .is_some_and(|script| script.watching_battlegrounds());
    state.watch(watching, &net, now);
    state.settle(&queue, now);
    if let Some(script) = script {
        script.set_battleground_snapshot(state.snapshot(
            watching,
            is_group_leader(&group, &me),
            &queue,
            maps.as_deref().map(|maps| &maps.0),
            now,
        ));
    }
}

#[derive(SystemParam)]
pub(crate) struct BattlegroundSteps<'w> {
    state: Option<ResMut<'w, BattlegroundState>>,
    net: Option<Res<'w, NetCommands>>,
    queue: Option<Res<'w, BattlefieldQueue>>,
    group: Option<Res<'w, GroupState>>,
    me: Option<Res<'w, SelfGuid>>,
}

impl BattlegroundSteps<'_> {
    pub(crate) fn apply(&mut self, intent: BattlegroundIntent) {
        let (Some(state), Some(net), Some(queue)) = (&mut self.state, &self.net, &self.queue)
        else {
            return;
        };
        let leader = self
            .group
            .as_deref()
            .zip(self.me.as_deref())
            .is_some_and(|(group, me)| is_group_leader(group, me));
        state.request(intent, leader, queue, net, Instant::now());
    }
}

fn join_result(code: u8) -> &'static str {
    match code {
        0 | 8 => "You joined the queue.",
        1 => "This battleground is disabled.",
        2 => "Deserter: wait before queuing.",
        3 => "This queue is unavailable at your level.",
        4 => "You are already in a battleground.",
        5 => "All three queue slots are in use.",
        6 => "Your group cannot join this queue.",
        7 => "Wait a moment and try again.",
        9 => "You are already in this queue.",
        10 => "Queuing is unavailable while loading or teleporting.",
        _ => "The server refused the queue request.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use benilla_protocol::messages::BattlefieldStatus;

    fn counts() -> Message {
        Message::Counts {
            rows: vec![QueueCounts {
                battleground: Battleground::WarsongGulch,
                min_level: 10,
                max_level: 19,
                alliance: 4,
                horde: 6,
                running: 1,
                // A cached "queued" bit must not override the client's stock slots.
                flags: 1,
            }],
            hour_state: 2,
            hour_seconds: 300,
        }
    }

    fn expect(rx: &crossbeam_channel::Receiver<ClientCommand>, opcode: u8, bytes: &[u8]) {
        assert!(matches!(
            rx.try_recv(),
            Ok(ClientCommand::KeldurnExtension { channel: CHANNEL, kind, payload })
                if kind == opcode && payload == bytes
        ));
    }

    #[test]
    fn discovery_and_tab_visibility_control_the_subscription() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let net = NetCommands(tx);
        let now = Instant::now();
        let mut state = BattlegroundState::default();
        state.watch(true, &net, now);
        assert!(rx.is_empty());

        state.enabled = true;
        state.watch(false, &net, now);
        expect(&rx, 1, &[2]);
        expect(&rx, 3, &[1]);
        assert!(!state.available);
        state.apply(counts(), now);
        assert!(state.available);

        state.watch(false, &net, now + SUBSCRIBE_INTERVAL);
        expect(&rx, 3, &[0]);
        state.watch(true, &net, now + SUBSCRIBE_INTERVAL * 2);
        expect(&rx, 3, &[1]);
        state.watch(true, &net, now + SUBSCRIBE_INTERVAL * 3);
        assert!(rx.is_empty());
    }

    #[test]
    fn group_join_requires_leadership_and_cannot_replace_stock_queue_state() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let net = NetCommands(tx);
        let mut queue = BattlefieldQueue::default();
        let now = Instant::now();
        let mut state = BattlegroundState::default();
        state.apply(counts(), now);
        let join = BattlegroundIntent::Join { id: 2, group: true };
        state.request(join, false, &queue, &net, now);
        assert!(rx.is_empty());
        state.request(join, true, &queue, &net, now);
        expect(&rx, 2, &[2, 1]);
        state.apply(Message::JoinResult(Battleground::WarsongGulch, 0), now);
        assert!(state.is_pending(Battleground::WarsongGulch));
        assert_eq!(
            state.snapshot(true, true, &queue, None, now).rows[0].queue_status,
            0
        );

        queue.apply(BattlefieldStatus {
            slot: 0,
            map_id: 489,
            bracket: 0,
            instance_id: 0,
            status: 1,
            time_ms: None,
            in_progress: None,
            queued: Some((0, 1000)),
        });
        state.settle(&queue, now);
        assert!(!state.is_pending(Battleground::WarsongGulch));
        let snapshot = state.snapshot(true, true, &queue, None, now);
        assert_eq!(snapshot.rows[0].queue_status, 1);
        assert!(snapshot.rows[0].can_leave);
        assert!(!snapshot.rows[0].can_join);
        state.request(BattlegroundIntent::Leave(2), true, &queue, &net, now);
        expect(&rx, 5, &[2]);
        state.request(BattlegroundIntent::Leave(2), true, &queue, &net, now);
        assert!(rx.is_empty());
    }
}
