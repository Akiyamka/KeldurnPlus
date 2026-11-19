//! Fork-owned dungeon finder: server snapshots, explicit player intents and no movement logic.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use benilla_protocol::messages::keldurn::dungeons::{
    self, Dungeon, DungeonCompletion, DungeonCounts, DungeonMessage, DungeonProposal,
    DungeonRequest, DungeonStatus, TravelAction,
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

pub(crate) struct DungeonPlugin;

impl Plugin for DungeonPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(DungeonState {
            enabled: std::env::var("KELDURN_DUNGEONS").as_deref() == Ok("1")
                && std::env::var("KELDURN_OFFLINE").as_deref() != Ok("1"),
            ..Default::default()
        })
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
    fn reset(&mut self) {
        let enabled = self.enabled;
        *self = Self {
            enabled,
            ..Default::default()
        };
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
        let extended = status.and_then(|(s, _)| s.extended.as_ref());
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
        let status_text = match status {
            Some((s, at)) if s.lockout > 0 && remaining(*at, s.lockout, now) > 0 => format!(
                "Finder cooldown: {} seconds",
                remaining(*at, s.lockout, now)
            ),
            Some((s, at)) if s.state == 2 => format!(
                "Group search · need T/H/D {}/{}/{} · {} seconds",
                s.need_tank,
                s.need_healer,
                s.need_damage,
                u64::from(s.waited).saturating_add(now.saturating_duration_since(*at).as_secs())
            ),
            Some((s, at)) if s.state == 1 => format!(
                "Searching for a group · {} seconds",
                u64::from(s.waited).saturating_add(now.saturating_duration_since(*at).as_secs())
            ),
            Some((s, _)) if s.state == 3 => "A group is ready for confirmation.".to_owned(),
            Some((s, _)) if s.state == 4 => {
                format!("Group destination: {}", self.name(s.destination))
            }
            _ if self.available => "Choose roles and dungeons to join the queue.".to_owned(),
            _ => "Dungeon finder is unavailable on this session.".to_owned(),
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
                queue_text: self
                    .counts
                    .get(&d.id)
                    .map(|c| {
                        format!(
                            "Solo T/H/D {}/{}/{} · Groups {}/{}/{}",
                            c.solo[0], c.solo[1], c.solo[2], c.group[0], c.group[1], c.group[2]
                        )
                    })
                    .unwrap_or_default(),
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
                        queue_text: format!(
                            "Level band T/H/D {}/{}/{}",
                            extended.tank, extended.healer, extended.damage
                        ),
                        ..Default::default()
                    },
                );
            }
        }
        DungeonSnapshot {
            available: self.available && self.connected,
            roles_allowed: class_roles(self.class),
            queued,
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
            completion: self.completion.as_ref().map(|c| DungeonCompletionView {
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
        if state.enabled {
            send(&net, DungeonRequest::Hello);
        }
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
    script: Option<NonSend<UiScript>>,
    own: Query<&ObjectStore, With<SelfPlayer>>,
    areas: Option<Res<crate::area::AreaTableRes>>,
    group: Option<Res<crate::ui_party::GroupState>>,
    me: Option<Res<SelfGuid>>,
) {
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
