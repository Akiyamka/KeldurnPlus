//! Fork-owned dungeon finder: server snapshots, explicit player intents and no movement logic.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use benilla_protocol::messages::keldurn::dungeons::{
    self, Dungeon, DungeonCompletion, DungeonCounts, DungeonHelloVersion, DungeonMessage,
    DungeonProposal, DungeonRequest, DungeonStatus, TravelAction,
};
use benilla_protocol::{SessionEvent, SessionEventKind};
use benilla_ui::script::keldurn_dungeons::{
    DungeonCompletionView, DungeonEntryView, DungeonIntent, DungeonProposalView, DungeonSnapshot,
};
use benilla_ui::script::UiScript;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::net::{ClientCommand, NetCommands, NetHandlerApp, ObjectStore, SelfGuid, SelfPlayer};

const PENDING_TIMEOUT: Duration = Duration::from_secs(3);
const HELLO_INTERVAL: Duration = Duration::from_secs(15);
const MAX_HELLO_ATTEMPTS: u8 = 3;

pub(crate) struct DungeonPlugin;

impl Plugin for DungeonPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(DungeonState::configured(
            std::env::var("KELDURN_EXTENSIONS").as_deref() == Ok("1"),
            std::env::var("KELDURN_OFFLINE").as_deref() == Ok("1"),
            std::env::var("KELDURN_DUNGEONS").as_deref() == Ok("1"),
        ))
        .net_handler(SessionEventKind::Connected, on_connected)
        .net_handler(SessionEventKind::LoggedOut, on_end)
        .net_handler(SessionEventKind::Disconnected, on_end)
        .net_handler(SessionEventKind::CharacterLoginFailed, on_end)
        .net_handler(SessionEventKind::KeldurnExtension, on_extension)
        .add_systems(
            Update,
            feed_snapshot
                .after(benilla_world::schedule::WorldStage::Net)
                .before(crate::ui_script::UiFeed),
        );
    }
}

#[derive(Resource, Default)]
pub(crate) struct DungeonState {
    enabled: bool,
    hello_version: DungeonHelloVersion,
    hello_attempts: u8,
    last_hello: Option<Instant>,
    connected: bool,
    available: bool,
    catalog: Vec<Dungeon>,
    counts: HashMap<u16, DungeonCounts>,
    names: HashMap<u16, String>,
    level: u32,
    class: u8,
    in_group: bool,
    own_leader: bool,
    party_members: u8,
    raid: bool,
    status: Option<(DungeonStatus, Instant)>,
    proposal: Option<(DungeonProposal, Instant)>,
    answered: Option<(u32, bool)>,
    completion: Option<DungeonCompletion>,
    notice: Option<String>,
    pending: Vec<(DungeonIntent, Instant)>,
}

impl DungeonState {
    fn configured(keldurn_profile: bool, offline: bool, extended: bool) -> Self {
        Self {
            enabled: keldurn_profile && !offline,
            hello_version: if extended {
                DungeonHelloVersion::Extended
            } else {
                DungeonHelloVersion::Legacy
            },
            ..Default::default()
        }
    }

    fn reset(&mut self) {
        let enabled = self.enabled;
        let hello_version = self.hello_version;
        *self = Self {
            enabled,
            hello_version,
            ..Default::default()
        };
    }

    /// Native `0x140adffc2..0x140ae0144`: immediate, then 15 s, at most three attempts.
    fn negotiate(&mut self, net: &NetCommands, now: Instant) {
        if !self.enabled
            || !self.connected
            || self.available
            || self.hello_attempts >= MAX_HELLO_ATTEMPTS
            || self
                .last_hello
                .is_some_and(|last| now.saturating_duration_since(last) < HELLO_INTERVAL)
        {
            return;
        }
        send(net, DungeonRequest::Hello(self.hello_version));
        // The native counter advances after an attempted enqueue, including an error result.
        self.hello_attempts += 1;
        self.last_hello = Some(now);
    }

    fn apply(&mut self, message: DungeonMessage, now: Instant) {
        if !self.enabled || !self.connected {
            return;
        }
        if let DungeonMessage::Catalog(rows) = message {
            self.catalog = rows;
            self.available = true;
            return;
        }
        match message {
            DungeonMessage::Status(status) => {
                if status.state != 3 {
                    self.proposal = None;
                    self.answered = None;
                }
                self.pending
                    .retain(|(p, _)| matches!(p, DungeonIntent::Answer { .. }));
                if let Some(notice) = reason_text(status.reason, status.lockout, status.stone_ban) {
                    self.notice = Some(notice);
                }
                self.status = Some((status, now));
            }
            DungeonMessage::Proposal(proposal) => {
                if self
                    .proposal
                    .as_ref()
                    .is_none_or(|(p, _)| p.id != proposal.id)
                {
                    self.answered = None;
                    self.pending
                        .retain(|(p, _)| !matches!(p, DungeonIntent::Answer { .. }));
                }
                self.proposal = Some((proposal, now));
            }
            DungeonMessage::Result { proposal, code } => {
                if self
                    .proposal
                    .as_ref()
                    .is_some_and(|(p, _)| p.id == proposal)
                {
                    self.proposal = None;
                    self.answered = None;
                    self.pending
                        .retain(|(p, _)| !matches!(p, DungeonIntent::Answer { .. }));
                    self.notice = Some(match code {
                        1 => "The server added you to the group.".to_owned(),
                        2 => "The server formed your group.".to_owned(),
                        4 => "The group proposal expired.".to_owned(),
                        5 => "This group is no longer available; queue status will update."
                            .to_owned(),
                        6 => "A member declined; queue status will update.".to_owned(),
                        _ => format!("Group proposal result: {code}."),
                    });
                }
            }
            DungeonMessage::Error { code, value } => {
                self.pending.clear();
                self.notice = Some(error_text(code, value));
            }
            DungeonMessage::Travel {
                dungeon: _,
                action,
                verdict,
                seconds,
            } => {
                self.pending
                    .retain(|(p, _)| !matches!(p, DungeonIntent::Enter | DungeonIntent::Return));
                self.notice = Some(travel_text(action, verdict, seconds));
            }
            DungeonMessage::Completion(completion) => self.completion = Some(completion),
            DungeonMessage::Counts(counts) => {
                self.counts = counts.into_iter().map(|c| (c.dungeon, c)).collect();
                self.pending
                    .retain(|(p, _)| !matches!(p, DungeonIntent::Counts));
            }
            DungeonMessage::Catalog(_) => unreachable!(),
        }
    }

    fn snapshot(&self, now: Instant) -> DungeonSnapshot {
        let status = self.status.as_ref();
        let extended = status
            .filter(|_| self.hello_version == DungeonHelloVersion::Extended)
            .and_then(|(s, _)| s.extended.as_ref());
        let in_group = self.in_group || status.is_some_and(|(s, _)| matches!(s.state, 2 | 4));
        let queued = status.is_some_and(|(s, _)| matches!(s.state, 1..=3));
        let proposal = self
            .proposal
            .as_ref()
            .map(|(p, at)| DungeonProposalView {
                id: p.id,
                dungeon: p.dungeon,
                role: p.role,
                seconds: remaining(*at, u32::from(p.seconds), now),
                answered: self.answered.is_some_and(|(id, _)| id == p.id),
            })
            .filter(|p| p.seconds != 0);
        let status_text = if !self.enabled {
            "Dungeon finder is disabled for this client profile.".to_owned()
        } else if !self.connected {
            "Enter the world to use the dungeon finder.".to_owned()
        } else if !self.available {
            if self.hello_attempts >= MAX_HELLO_ATTEMPTS
                && self
                    .last_hello
                    .is_some_and(|last| now.saturating_duration_since(last) >= HELLO_INTERVAL)
            {
                "Dungeon finder is still unavailable. Re-enter the world to retry.".to_owned()
            } else {
                "Waiting for the server's dungeon finder.".to_owned()
            }
        } else {
            match status {
                Some((s, at)) if s.lockout > 0 && remaining(*at, s.lockout, now) > 0 => format!(
                    "Finder cooldown: {} seconds",
                    remaining(*at, s.lockout, now)
                ),
                Some((s, at)) if s.state == 2 => format!(
                    "Group search · need {} · {} seconds",
                    roles_text(s.need_tank, s.need_healer, s.need_damage),
                    u64::from(s.waited)
                        .saturating_add(now.saturating_duration_since(*at).as_secs())
                ),
                Some((s, at)) if s.state == 1 => format!(
                    "Searching for a group · {} seconds",
                    u64::from(s.waited)
                        .saturating_add(now.saturating_duration_since(*at).as_secs())
                ),
                Some((s, _)) if s.state == 3 => "A group is ready for confirmation.".to_owned(),
                Some((s, _)) if s.state == 4 => {
                    format!("Group destination: {}", self.name(s.destination))
                }
                _ => "Choose roles and dungeons to join the queue.".to_owned(),
            }
        };
        let mut catalog: Vec<DungeonEntryView> = self
            .catalog
            .iter()
            .map(|d| DungeonEntryView {
                id: d.id,
                name: self.name(d.id),
                min_level: d.min_level,
                max_level: d.max_level,
                // Native desktop `KeldurnLFG.xml:199`: a party may select a lower-level dungeon.
                eligible: self.level >= u32::from(d.min_level)
                    && (in_group || self.level <= u32::from(d.max_level)),
                solo_text: self.counts.get(&d.id).map_or_else(String::new, |c| {
                    format!(
                        "Solo queue · {}",
                        roles_text(c.solo[0], c.solo[1], c.solo[2])
                    )
                }),
                group_text: self.counts.get(&d.id).map_or_else(String::new, |c| {
                    format!(
                        "Group queue · {}",
                        roles_text(c.group[0], c.group[1], c.group[2])
                    )
                }),
            })
            .collect();
        // Native desktop adds roulette locally only after extended status (`KeldurnLFG.xml:204`).
        if !in_group && catalog.iter().any(|d| d.eligible) && !catalog.iter().any(|d| d.id == 0) {
            if let Some(extended) = extended {
                catalog.insert(
                    0,
                    DungeonEntryView {
                        id: 0,
                        name: self.name(0),
                        eligible: true,
                        solo_text: format!(
                            "Level band · {}",
                            roles_text(extended.tank, extended.healer, extended.damage)
                        ),
                        ..Default::default()
                    },
                );
            }
        }
        DungeonSnapshot {
            available: self.enabled && self.available && self.connected,
            roles_allowed: class_roles(self.class),
            queued,
            solo_damage_queue: status.is_some_and(|(s, _)| s.state == 1 && s.roles == 4),
            queue_locked: status.is_some_and(|(s, at)| remaining(*at, s.lockout, now) > 0),
            queue_roles: status.map_or(0, |(s, _)| s.roles),
            queued_dungeons: status.map_or_else(Vec::new, |(s, _)| s.dungeons.clone()),
            busy: self.pending.iter().any(|(intent, at)| {
                !matches!(intent, DungeonIntent::Counts)
                    && now.saturating_duration_since(*at) < PENDING_TIMEOUT
            }),
            in_group,
            leader: self.own_leader || status.is_some_and(|(s, _)| s.leader),
            party_members: self.party_members.max(extended.map_or(0, |e| e.members)),
            raid: self.raid,
            can_enter: extended.is_some_and(|s| s.travel),
            can_return: extended.is_some_and(|s| s.returning),
            status_text,
            notice: self.notice.clone(),
            catalog,
            proposal,
            completion: self
                .completion
                .as_ref()
                .filter(|_| self.hello_version == DungeonHelloVersion::Extended)
                .map(|c| DungeonCompletionView {
                    dungeon: c.dungeon,
                    bags: u32::from(c.bags),
                    insignias: u32::from(c.insignias),
                }),
        }
    }

    fn name(&self, id: u16) -> String {
        if id == 0 {
            "Random dungeon".to_owned()
        } else {
            self.names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("Dungeon {id}"))
        }
    }

    fn sent(&mut self, intent: DungeonIntent, now: Instant) {
        if !matches!(intent, DungeonIntent::Counts) {
            self.notice = None;
        }
        if let DungeonIntent::Answer { id, accept } = &intent {
            self.answered = Some((*id, *accept));
        }
        self.pending.push((intent, now));
    }
}

/// Role counts as the finder shows them: "Tank: 1, Heal: 0, DD: 3".
fn roles_text(
    tank: impl std::fmt::Display,
    healer: impl std::fmt::Display,
    damage: impl std::fmt::Display,
) -> String {
    format!("Tank: {tank}, Heal: {healer}, DD: {damage}")
}

fn remaining(at: Instant, seconds: u32, now: Instant) -> u32 {
    seconds.saturating_sub(
        now.saturating_duration_since(at)
            .as_secs()
            .min(u64::from(u32::MAX)) as u32,
    )
}

fn send(net: &NetCommands, request: DungeonRequest) -> bool {
    let Some(body) = request.encode() else {
        return false;
    };
    net.0
        .send(ClientCommand::KeldurnExtension {
            channel: 1,
            kind: body[6],
            payload: body[7..].to_vec(),
        })
        .is_ok()
}

fn on_connected(In(ev): In<SessionEvent>, mut state: ResMut<DungeonState>, net: Res<NetCommands>) {
    if let SessionEvent::Connected { .. } = ev {
        state.reset();
        state.connected = true;
        state.negotiate(&net, Instant::now());
    }
}

fn on_end(In(ev): In<SessionEvent>, mut state: ResMut<DungeonState>) {
    if matches!(
        ev,
        SessionEvent::LoggedOut
            | SessionEvent::Disconnected { .. }
            | SessionEvent::CharacterLoginFailed { .. }
    ) {
        state.reset();
    }
}

fn on_extension(In(ev): In<SessionEvent>, mut state: ResMut<DungeonState>) {
    if let SessionEvent::KeldurnExtension(extension) = ev {
        if let Some(envelope) = extension.envelope().filter(|e| e.channel == 1) {
            if let Some(message) = dungeons::decode(envelope.kind, envelope.payload) {
                state.apply(message, Instant::now());
            }
        }
    }
}

fn feed_snapshot(
    mut state: ResMut<DungeonState>,
    net: Res<NetCommands>,
    script: Option<NonSend<UiScript>>,
    own: Query<&ObjectStore, With<SelfPlayer>>,
    areas: Option<Res<crate::area::AreaTableRes>>,
    group: Option<Res<crate::ui_party::GroupState>>,
    me: Option<Res<SelfGuid>>,
) {
    state.negotiate(&net, Instant::now());
    if state.connected {
        if let Ok(own) = own.single() {
            state.level = own.0.unit_level().unwrap_or(0);
            state.class = own.0.unit_class().unwrap_or(0);
        }
    }
    if let Some(group) = group.filter(|_| state.connected) {
        state.in_group = group.in_group;
        state.own_leader = me
            .as_ref()
            .and_then(|m| m.0)
            .is_some_and(|m| group.in_group && group.leader == m);
        state.party_members = if group.in_group {
            (group.members.len() + 1).min(40) as u8
        } else {
            0
        };
        state.raid = group.in_group && group.group_type != 0;
    }
    if let Some(areas) = areas {
        // Native `0x140ae08c7..0x140ae09ee` names the first u32 through a 56-byte keyed
        // row; AreaTable is inferred from that schema, while MapCatalog's name row is 32 bytes.
        state.names = state
            .catalog
            .iter()
            .filter_map(|d| {
                let name = areas.0.name(d.lookup_a)?;
                let name = wing_name(d.wing)
                    .map_or_else(|| name.to_owned(), |wing| format!("{name}: {wing}"));
                Some((d.id, name))
            })
            .collect();
    }
    if let Some(script) = script {
        script.set_dungeon_snapshot(state.snapshot(Instant::now()));
    }
}

/// Native suffix tables at `0x14581fb58`/`0x14581fb68`; zero and future values add no suffix.
fn wing_name(wing: u8) -> Option<&'static str> {
    wing.checked_sub(1).and_then(|i| {
        [
            "Graveyard",
            "Library",
            "Armory",
            "Cathedral",
            "East",
            "West",
            "North",
            "Purple",
            "Orange",
            "Detention",
            "Lower City",
            "Hordemar",
            "Spiders",
            "Live",
        ]
        .get(usize::from(i))
        .copied()
    })
}

/// Native consumer `0x140ae0469` indexes this table by class minus one (`0x14581fb48`).
fn class_roles(class: u8) -> u8 {
    class
        .checked_sub(1)
        .and_then(|c| {
            [5, 7, 4, 4, 6, 0, 6, 4, 4, 0, 7]
                .get(usize::from(c))
                .copied()
        })
        .unwrap_or(0)
}

#[derive(SystemParam)]
pub(crate) struct DungeonSteps<'w> {
    state: Option<ResMut<'w, DungeonState>>,
    net: Option<Res<'w, NetCommands>>,
}

impl DungeonSteps<'_> {
    pub(crate) fn apply(&mut self, script: &UiScript, intent: DungeonIntent) {
        let (Some(state), Some(net)) = (&mut self.state, &self.net) else {
            return;
        };
        let now = Instant::now();
        state
            .pending
            .retain(|(_, at)| now.saturating_duration_since(*at) < PENDING_TIMEOUT);
        if state.pending.iter().any(|(p, _)| *p == intent) {
            return;
        }
        if let Err(reason) = state.snapshot(now).validate(&intent) {
            state.notice = Some(reason.to_owned());
            script.set_dungeon_snapshot(state.snapshot(now));
            return;
        }
        let request = match &intent {
            DungeonIntent::Join { roles, dungeons } => DungeonRequest::Join {
                roles: *roles,
                dungeons: dungeons.clone(),
            },
            DungeonIntent::CallToArms { role, dungeon } => DungeonRequest::Join {
                roles: *role,
                dungeons: vec![*dungeon],
            },
            DungeonIntent::Leave => DungeonRequest::Leave,
            DungeonIntent::Counts => DungeonRequest::Counts,
            DungeonIntent::FindMore {
                dungeon,
                tank,
                healer,
                damage,
            } => DungeonRequest::FindMore {
                dungeon: *dungeon,
                tank: *tank,
                healer: *healer,
                damage: *damage,
            },
            DungeonIntent::SetDestination(dungeon) => DungeonRequest::SetDestination(*dungeon),
            DungeonIntent::Answer { id, accept } => DungeonRequest::Answer {
                proposal: *id,
                accept: *accept,
            },
            DungeonIntent::Enter => DungeonRequest::Travel(TravelAction::Enter),
            DungeonIntent::Return => DungeonRequest::Travel(TravelAction::Return),
        };
        if send(net, request) {
            state.sent(intent, now);
        } else {
            state.notice = Some("The game connection is unavailable.".to_owned());
        }
        script.set_dungeon_snapshot(state.snapshot(now));
    }
}

fn error_text(code: u8, value: u32) -> String {
    match code {
        1 => "Only the group leader can make this request.".to_owned(),
        2 => "The group has no open slots.".to_owned(),
        3 => "Leave the raid group before using the finder.".to_owned(),
        4 => "The server rejected the dungeon selection.".to_owned(),
        5 => "A selected dungeon does not fit your level.".to_owned(),
        6 => format!("The server refused dungeon {value}."),
        7 => "The finder is unavailable in battlegrounds.".to_owned(),
        8 => "The server disabled the finder.".to_owned(),
        9 => "Please wait before another request.".to_owned(),
        10 => "The server rejected a role for your class.".to_owned(),
        11 => "Select the roles missing from your group.".to_owned(),
        12 => format!("The group's destination is locked for {value} seconds."),
        13 => "Finish combat before using the finder.".to_owned(),
        14 => "Stop searching before changing the destination.".to_owned(),
        15 => "Leave the group before searching alone.".to_owned(),
        16 => "This request requires a group.".to_owned(),
        _ => format!("Finder request refused (code {code}, value {value})."),
    }
}

fn reason_text(reason: u8, lockout: u32, stone_ban: u32) -> Option<String> {
    Some(match reason {
        0 => return None,
        3 => "Your level no longer matches the queue.".to_owned(),
        4 => "The server removed the offline queue entry.".to_owned(),
        6 | 7 | 12 => format!("The server suspended finder access for {lockout} seconds."),
        9 => "The server has disabled the dungeon finder.".to_owned(),
        10 => "Your group is complete.".to_owned(),
        13 | 14 => format!("Meeting stone access is suspended for {stone_ban} seconds."),
        15 => "The battleground queue ended your dungeon search.".to_owned(),
        16 => "You declined the proposal; the server will update your queue status.".to_owned(),
        17 => "The proposal timed out; the server will update your queue status.".to_owned(),
        _ => format!("Finder status changed (reason {reason})."),
    })
}

fn travel_text(action: u8, verdict: u8, seconds: u32) -> String {
    match verdict {
        0 if action == 2 => "The server accepted your return request.".to_owned(),
        0 => "The server accepted your dungeon travel request.".to_owned(),
        1 => "The server disabled dungeon travel.".to_owned(),
        2 => "The server has no destination or return point.".to_owned(),
        3 => "Resurrect before requesting travel.".to_owned(),
        4 => "Finish combat or your duel before requesting travel.".to_owned(),
        5 => "Leave the battleground before requesting travel.".to_owned(),
        6 => format!("Travel cooldown: {seconds} seconds."),
        7 => "The dungeon entrance is currently unavailable.".to_owned(),
        8 => "A taxi or summon restriction prevents travel.".to_owned(),
        _ => format!("Travel refused by the server (code {verdict})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use benilla_protocol::messages::keldurn::dungeons::DungeonExtendedStatus;

    fn state() -> DungeonState {
        DungeonState {
            enabled: true,
            hello_version: DungeonHelloVersion::Extended,
            connected: true,
            available: true,
            level: 10,
            class: 1,
            catalog: vec![Dungeon {
                id: 1,
                lookup_a: 2437,
                lookup_b: 389,
                wing: 14,
                min_level: 10,
                max_level: 20,
            }],
            ..Default::default()
        }
    }

    fn proposal() -> DungeonProposal {
        DungeonProposal {
            id: 7,
            dungeon: 1,
            role: 1,
            new_party: true,
            members: 5,
            mixed: false,
            seconds: 25,
            travel: true,
            roulette: false,
            cta: 0,
        }
    }

    fn hello_payload(command: ClientCommand) -> Vec<u8> {
        match command {
            ClientCommand::KeldurnExtension {
                channel: 1,
                kind: 1,
                payload,
            } => payload,
            _ => panic!("expected the finder hello"),
        }
    }

    #[test]
    fn profile_and_offline_gate_both_native_hello_versions() {
        let now = Instant::now();
        for (profile, offline, extended, expected) in [
            (true, false, false, Some(1)),
            (true, false, true, Some(2)),
            (false, false, false, None),
            (false, false, true, None),
            (true, true, false, None),
            (true, true, true, None),
        ] {
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut s = DungeonState::configured(profile, offline, extended);
            s.connected = true;
            s.negotiate(&NetCommands(tx), now);
            assert_eq!(
                rx.try_recv().ok().map(hello_payload),
                expected.map(|v| vec![v])
            );
            assert_eq!(s.hello_attempts, u8::from(expected.is_some()));
        }
    }

    #[test]
    fn production_handlers_and_ui_feed_negotiate_stop_and_restart_without_a_server() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let (tx, rx) = crossbeam_channel::unbounded();
        world.insert_resource(NetCommands(tx));
        world.insert_resource(DungeonState::configured(true, false, false));
        let connected = || SessionEvent::Connected {
            self_guid: 42,
            name: "Fixture".to_owned(),
            billing: Default::default(),
            tutorial_flags: None,
            addon_info: None,
        };
        world
            .run_system_once_with(on_connected, connected())
            .unwrap();
        assert_eq!(hello_payload(rx.try_recv().unwrap()), [1]);
        world.run_system_once(feed_snapshot).unwrap();
        assert!(rx.try_recv().is_err());
        world.resource_mut::<DungeonState>().last_hello = Some(Instant::now() - HELLO_INTERVAL);
        world.run_system_once(feed_snapshot).unwrap();
        assert_eq!(
            hello_payload(rx.try_recv().unwrap()),
            [1],
            "the production UI feed drives retries"
        );

        let incoming = |channel, payload: &[u8]| {
            let bytes =
                benilla_protocol::messages::keldurn_extension(channel, 101, payload).unwrap();
            let (packet, _) = benilla_protocol::messages::parse_server_with_tail(
                benilla_protocol::messages::opcode::MSG_LOOKING_FOR_GROUP,
                &bytes,
            )
            .unwrap();
            benilla_protocol::decode(packet).pop().unwrap()
        };
        for event in [incoming(3, &[0]), incoming(1, &[1])] {
            world.run_system_once_with(on_extension, event).unwrap();
            assert!(!world.resource::<DungeonState>().available);
        }
        world
            .run_system_once_with(on_extension, incoming(1, &[0]))
            .unwrap();
        assert!(world.resource::<DungeonState>().available);
        world.resource_mut::<DungeonState>().last_hello = Some(Instant::now() - HELLO_INTERVAL);
        world.run_system_once(feed_snapshot).unwrap();
        assert!(
            rx.try_recv().is_err(),
            "accepted catalog stops the production retry path"
        );
        for end in [
            SessionEvent::LoggedOut,
            SessionEvent::CharacterLoginFailed { result: 1 },
            SessionEvent::Disconnected {
                reason: "fixture disconnect".to_owned(),
                end: benilla_protocol::SessionEnd::Lost,
            },
        ] {
            world.run_system_once_with(on_end, end).unwrap();
            let state = world.resource::<DungeonState>();
            assert!(!state.connected && !state.available);
            assert_eq!(state.hello_attempts, 0);
            assert!(state.last_hello.is_none());
            world
                .run_system_once_with(on_connected, connected())
                .unwrap();
            assert_eq!(hello_payload(rx.try_recv().unwrap()), [1]);
            assert_eq!(world.resource::<DungeonState>().hello_attempts, 1);
        }
    }

    #[test]
    fn hello_is_immediate_then_every_fifteen_seconds_at_most_three_attempts() {
        let now = Instant::now();
        for extended in [false, true] {
            let (tx, rx) = crossbeam_channel::unbounded();
            let net = NetCommands(tx);
            let mut s = DungeonState::configured(true, false, extended);
            s.negotiate(&net, now);
            assert!(rx.try_recv().is_err(), "no world connection yet");
            s.connected = true;
            s.negotiate(&net, now);
            assert_eq!(
                hello_payload(rx.try_recv().unwrap()),
                [if extended { 2 } else { 1 }]
            );
            s.negotiate(&net, now + Duration::from_millis(14_999));
            assert!(rx.try_recv().is_err());
            s.negotiate(&net, now + HELLO_INTERVAL);
            assert_eq!(
                hello_payload(rx.try_recv().unwrap()),
                [if extended { 2 } else { 1 }]
            );
            s.negotiate(&net, now + Duration::from_millis(29_999));
            assert!(rx.try_recv().is_err());
            s.negotiate(&net, now + HELLO_INTERVAL * 2);
            assert_eq!(
                hello_payload(rx.try_recv().unwrap()),
                [if extended { 2 } else { 1 }]
            );
            assert!(s
                .snapshot(now + Duration::from_secs(30))
                .status_text
                .starts_with("Waiting"));
            assert!(s
                .snapshot(now + Duration::from_secs(45))
                .status_text
                .contains("Re-enter"));
            s.negotiate(&net, now + Duration::from_secs(300));
            assert!(rx.try_recv().is_err());
            assert_eq!(s.hello_attempts, 3);
        }
    }

    #[test]
    fn accepted_catalog_stops_retry_and_reset_restarts_negotiation_for_the_next_character() {
        let now = Instant::now();
        let (tx, rx) = crossbeam_channel::unbounded();
        let net = NetCommands(tx);
        let mut s = DungeonState::configured(true, false, false);
        s.connected = true;
        s.negotiate(&net, now);
        assert_eq!(hello_payload(rx.try_recv().unwrap()), [1]);
        s.apply(DungeonMessage::Status(DungeonStatus::default()), now);
        s.negotiate(&net, now + HELLO_INTERVAL);
        assert_eq!(
            hello_payload(rx.try_recv().unwrap()),
            [1],
            "status alone is not the catalog"
        );
        s.apply(DungeonMessage::Catalog(vec![]), now + HELLO_INTERVAL);
        s.negotiate(&net, now + HELLO_INTERVAL * 2);
        assert!(rx.try_recv().is_err());
        assert!(
            s.snapshot(now).available,
            "even an empty native catalog acknowledges availability"
        );
        s.reset();
        assert!(s.enabled && !s.connected && !s.available);
        assert_eq!(s.hello_version, DungeonHelloVersion::Legacy);
        assert_eq!(s.hello_attempts, 0);
        assert!(s.last_hello.is_none());
        s.negotiate(&net, now + Duration::from_secs(100));
        assert!(rx.try_recv().is_err());
        s.connected = true;
        s.negotiate(&net, now + Duration::from_secs(100));
        assert_eq!(hello_payload(rx.try_recv().unwrap()), [1]);
    }

    #[test]
    fn failed_hello_enqueue_consumes_one_native_attempt_without_a_tight_retry_loop() {
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(rx);
        let now = Instant::now();
        let net = NetCommands(tx);
        let mut s = DungeonState::configured(true, false, true);
        s.connected = true;
        s.negotiate(&net, now);
        s.negotiate(&net, now + Duration::from_millis(1));
        assert_eq!(s.hello_attempts, 1);
        s.negotiate(&net, now + HELLO_INTERVAL);
        assert_eq!(s.hello_attempts, 2);
    }

    #[test]
    fn unavailable_status_distinguishes_profile_connection_and_negotiation() {
        let now = Instant::now();
        let disabled = DungeonState::configured(false, false, true);
        assert!(disabled
            .snapshot(now)
            .status_text
            .contains("disabled for this client profile"));
        let mut s = DungeonState::configured(true, false, false);
        assert!(s.snapshot(now).status_text.contains("Enter the world"));
        s.connected = true;
        assert!(s
            .snapshot(now)
            .status_text
            .starts_with("Waiting for the server"));
        s.hello_attempts = MAX_HELLO_ATTEMPTS;
        s.last_hello = Some(now);
        assert!(s
            .snapshot(now + HELLO_INTERVAL)
            .status_text
            .contains("Re-enter the world"));
        s.apply(DungeonMessage::Catalog(vec![]), now);
        assert!(s.snapshot(now).status_text.contains("Choose roles"));
    }

    #[test]
    fn legacy_catalog_enables_basic_finder_but_not_extended_travel_or_roulette() {
        let now = Instant::now();
        let mut s = state();
        s.hello_version = DungeonHelloVersion::Legacy;
        s.apply(
            DungeonMessage::Status(DungeonStatus {
                extended: Some(DungeonExtendedStatus {
                    travel: true,
                    returning: true,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            now,
        );
        let view = s.snapshot(now);
        assert!(view.available);
        assert!(!view.can_enter && !view.can_return);
        assert!(!view.catalog.iter().any(|d| d.id == 0));
        assert!(view
            .validate(&DungeonIntent::Join {
                roles: 4,
                dungeons: vec![1]
            })
            .is_ok());
    }

    #[test]
    fn status_before_catalog_is_retained_but_cannot_enable_actions() {
        let now = Instant::now();
        let mut s = state();
        s.available = false;
        s.catalog.clear();
        s.apply(
            DungeonMessage::Status(DungeonStatus {
                state: 1,
                roles: 5,
                dungeons: vec![1],
                waited: 42,
                ..Default::default()
            }),
            now,
        );
        assert!(!s.snapshot(now).available);
        assert!(s.snapshot(now).validate(&DungeonIntent::Leave).is_err());
        s.apply(DungeonMessage::Catalog(state().catalog), now);
        let view = s.snapshot(now + Duration::from_secs(3));
        assert!(view.available && view.queued);
        assert_eq!(view.queue_roles, 5);
        assert_eq!(view.queued_dungeons, [1]);
        assert!(view.status_text.contains("45 seconds"));
    }

    #[test]
    fn current_level_and_native_class_masks_gate_queue_selection() {
        let mut s = state();
        let now = Instant::now();
        for (level, expected) in [(9, false), (10, true), (20, true), (21, false)] {
            s.level = level;
            assert_eq!(s.snapshot(now).catalog[0].eligible, expected);
        }
        for (class, mask) in (1..=11).zip([5, 7, 4, 4, 6, 0, 6, 4, 4, 0, 7]) {
            assert_eq!(class_roles(class), mask);
        }
        assert_eq!(class_roles(0), 0);
        assert_eq!(class_roles(255), 0);
        assert_eq!(wing_name(14), Some("Live"));
        assert_eq!(wing_name(0), None);
        assert_eq!(wing_name(255), None);
    }

    #[test]
    fn party_leaders_can_choose_lower_dungeons_but_solo_and_below_minimum_cannot() {
        let now = Instant::now();
        let mut s = state();
        s.level = 60;
        assert!(s
            .snapshot(now)
            .validate(&DungeonIntent::Join {
                roles: 4,
                dungeons: vec![1]
            })
            .is_err());
        s.in_group = true;
        s.own_leader = true;
        s.party_members = 2;
        assert!(s
            .snapshot(now)
            .validate(&DungeonIntent::SetDestination(1))
            .is_ok());
        assert!(s
            .snapshot(now)
            .validate(&DungeonIntent::FindMore {
                dungeon: 1,
                tank: 1,
                healer: 1,
                damage: 1
            })
            .is_ok());
        s.level = 9;
        assert!(s
            .snapshot(now)
            .validate(&DungeonIntent::SetDestination(1))
            .is_err());
        s.in_group = false;
        assert!(!s.snapshot(now).catalog[0].eligible);
    }

    #[test]
    fn roulette_is_a_synthetic_solo_choice_only_after_extended_status() {
        let now = Instant::now();
        let mut s = state();
        assert!(!s.snapshot(now).catalog.iter().any(|d| d.id == 0));
        s.apply(
            DungeonMessage::Status(DungeonStatus {
                extended: Some(DungeonExtendedStatus::default()),
                ..Default::default()
            }),
            now,
        );
        assert_eq!(s.catalog.len(), 1, "never invent a wire catalog record");
        assert!(s
            .snapshot(now)
            .validate(&DungeonIntent::Join {
                roles: 4,
                dungeons: vec![0]
            })
            .is_ok());
        s.in_group = true;
        s.own_leader = true;
        assert!(!s.snapshot(now).catalog.iter().any(|d| d.id == 0));
        assert!(s
            .snapshot(now)
            .validate(&DungeonIntent::SetDestination(0))
            .is_err());
    }

    #[test]
    fn proposal_expiry_matching_results_and_pending_deadline_are_session_local() {
        let now = Instant::now();
        let mut s = state();
        s.apply(DungeonMessage::Proposal(proposal()), now);
        assert_eq!(
            s.snapshot(now + Duration::from_secs(24))
                .proposal
                .unwrap()
                .seconds,
            1
        );
        assert!(s.snapshot(now + Duration::from_secs(25)).proposal.is_none());
        s.sent(
            DungeonIntent::Answer {
                id: 7,
                accept: true,
            },
            now,
        );
        assert!(s.snapshot(now).proposal.unwrap().answered);
        assert!(s.snapshot(now).busy);
        assert!(!s.snapshot(now + PENDING_TIMEOUT).busy);
        assert!(
            s.snapshot(now + Duration::from_secs(4))
                .proposal
                .unwrap()
                .answered
        );
        assert!(s
            .snapshot(now + Duration::from_secs(4))
            .validate(&DungeonIntent::Answer {
                id: 7,
                accept: false
            })
            .is_err());
        s.apply(
            DungeonMessage::Proposal(proposal()),
            now + Duration::from_secs(4),
        );
        assert!(
            s.snapshot(now + Duration::from_secs(4))
                .proposal
                .unwrap()
                .answered
        );
        s.apply(
            DungeonMessage::Result {
                proposal: 99,
                code: 1,
            },
            now,
        );
        assert!(
            s.proposal.is_some(),
            "stale result must not dismiss the current proposal"
        );
        s.apply(
            DungeonMessage::Result {
                proposal: 7,
                code: 6,
            },
            now,
        );
        assert!(s.proposal.is_none());
        assert!(s.answered.is_none());
        assert!(s.pending.is_empty());
        assert!(s.notice.as_ref().unwrap().contains("declined"));
        s.apply(DungeonMessage::Proposal(proposal()), now);
        s.sent(
            DungeonIntent::Answer {
                id: 7,
                accept: true,
            },
            now,
        );
        let mut next = proposal();
        next.id = 8;
        s.apply(DungeonMessage::Proposal(next), now + Duration::from_secs(4));
        assert!(
            !s.snapshot(now + Duration::from_secs(4))
                .proposal
                .unwrap()
                .answered
        );
    }

    #[test]
    fn travel_return_and_failure_follow_server_status_without_simulated_movement() {
        let now = Instant::now();
        let mut s = state();
        let status = DungeonStatus {
            state: 4,
            destination: 1,
            extended: Some(DungeonExtendedStatus {
                travel: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        s.apply(DungeonMessage::Status(status.clone()), now);
        assert!(s.snapshot(now).validate(&DungeonIntent::Enter).is_ok());
        assert!(s.snapshot(now).validate(&DungeonIntent::Return).is_err());
        s.pending.push((DungeonIntent::Enter, now));
        s.apply(
            DungeonMessage::Travel {
                dungeon: 1,
                action: 1,
                verdict: 4,
                seconds: 0,
            },
            now,
        );
        assert!(s.pending.is_empty());
        assert!(s.snapshot(now).can_enter);
        assert!(!s.snapshot(now).can_return);
        assert!(s.notice.as_ref().unwrap().contains("combat"));
        s.apply(
            DungeonMessage::Travel {
                dungeon: 1,
                action: 1,
                verdict: 0,
                seconds: 0,
            },
            now,
        );
        assert!(
            !s.snapshot(now).can_return,
            "accepting travel does not invent a return point"
        );
        let mut returned = status;
        returned.extended = Some(DungeonExtendedStatus {
            returning: true,
            ..Default::default()
        });
        s.apply(DungeonMessage::Status(returned), now);
        assert!(!s.snapshot(now).can_enter);
        assert!(s.snapshot(now).can_return);
    }

    #[test]
    fn server_refusal_releases_pending_and_logout_clears_every_character_field() {
        let now = Instant::now();
        let mut s = state();
        s.pending.push((
            DungeonIntent::Join {
                roles: 4,
                dungeons: vec![1],
            },
            now,
        ));
        assert!(s.snapshot(now).busy);
        assert!(!s.snapshot(now).queued);
        s.apply(DungeonMessage::Error { code: 10, value: 0 }, now);
        assert!(!s.snapshot(now).busy);
        assert!(!s.snapshot(now).queued);
        assert!(s.notice.as_ref().unwrap().contains("class"));
        s.apply(DungeonMessage::Proposal(proposal()), now);
        s.reset();
        assert!(s.enabled);
        assert!(!s.connected);
        assert!(!s.available);
        assert!(
            s.catalog.is_empty()
                && s.counts.is_empty()
                && s.names.is_empty()
                && s.status.is_none()
                && s.proposal.is_none()
                && s.completion.is_none()
                && s.notice.is_none()
                && s.pending.is_empty()
        );
        s.apply(DungeonMessage::Catalog(state().catalog), now);
        assert!(!s.available);
        s.connected = true;
        s.enabled = false;
        s.apply(DungeonMessage::Catalog(state().catalog), now);
        assert!(!s.available);
    }

    #[test]
    fn call_to_arms_replaces_a_solo_damage_queue_with_a_single_join_request() {
        use bevy::ecs::system::SystemState;
        let mut world = World::new();
        let now = Instant::now();
        let mut state = state();
        state.apply(
            DungeonMessage::Status(DungeonStatus {
                state: 1,
                roles: 4,
                dungeons: vec![1],
                ..Default::default()
            }),
            now,
        );
        world.insert_resource(state);
        let (tx, rx) = crossbeam_channel::unbounded();
        world.insert_resource(NetCommands(tx));
        let script = UiScript::new().unwrap();
        let mut params = SystemState::<DungeonSteps>::new(&mut world);
        params.get_mut(&mut world).apply(
            &script,
            DungeonIntent::Join {
                roles: 1,
                dungeons: vec![1],
            },
        );
        assert!(rx.try_recv().is_err());
        let invite = DungeonIntent::CallToArms {
            role: 1,
            dungeon: 1,
        };
        params.get_mut(&mut world).apply(&script, invite.clone());
        assert!(matches!(
            rx.try_recv().unwrap(),
            ClientCommand::KeldurnExtension { channel: 1, kind: 2, payload }
                if payload == [1, 1, 1, 0]
        ));
        assert_eq!(script.dungeon_snapshot().queue_roles, 4);
        params.get_mut(&mut world).apply(&script, invite);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn answer_latch_requires_successful_local_send_and_blocks_opposite_choice() {
        use bevy::ecs::system::SystemState;
        let mut world = World::new();
        let now = Instant::now();
        let mut s = state();
        s.apply(DungeonMessage::Proposal(proposal()), now);
        world.insert_resource(s);
        let (tx, rx) = crossbeam_channel::unbounded();
        world.insert_resource(NetCommands(tx));
        let script = UiScript::new().unwrap();
        let mut params = SystemState::<DungeonSteps>::new(&mut world);
        params.get_mut(&mut world).apply(
            &script,
            DungeonIntent::Answer {
                id: 7,
                accept: true,
            },
        );
        let command = rx.try_recv().unwrap();
        assert!(
            matches!(command,ClientCommand::KeldurnExtension {channel:1,kind:5,payload} if payload==[7,0,0,0,1])
        );
        assert_eq!(world.resource::<DungeonState>().answered, Some((7, true)));
        params.get_mut(&mut world).apply(
            &script,
            DungeonIntent::Answer {
                id: 7,
                accept: false,
            },
        );
        assert!(rx.try_recv().is_err());
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(rx);
        world.insert_resource(NetCommands(tx));
        let mut s = state();
        s.apply(DungeonMessage::Proposal(proposal()), now);
        world.insert_resource(s);
        params.get_mut(&mut world).apply(
            &script,
            DungeonIntent::Answer {
                id: 7,
                accept: true,
            },
        );
        assert!(world.resource::<DungeonState>().answered.is_none());
        assert!(world.resource::<DungeonState>().pending.is_empty());
        assert!(world
            .resource::<DungeonState>()
            .notice
            .as_ref()
            .unwrap()
            .contains("connection"));
    }
}
