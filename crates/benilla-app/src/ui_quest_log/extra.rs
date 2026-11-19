//! Keldurn's session-only quest window; no extra field is inserted into `ObjectFields`.
//!
//! Policy where the native consumer has not been recovered: snapshots replace all twenty
//! shadow rows, deltas replace one, and capacity only masks visibility. Hidden rows survive
//! capacity changes until a server row replaces them. A zero quest id is the ordinary empty
//! slot sentinel. Logout, a failed character login and disconnect discard this session state.

use bevy::prelude::*;

use benilla_protocol::messages::keldurn::quests::{
    KeldurnExtraQuestMessage, KeldurnExtraQuestRecord, CHANNEL, EXTRA_SLOTS, FIRST_EXTRA_SLOT,
    HELLO_KIND, HELLO_PAYLOAD, MAX_CAPACITY,
};
use benilla_protocol::{ObjectFields, SessionEvent, SessionEventKind};
use benilla_ui::script::{QuestLogSlotsView, QuestSlotView};

use crate::net::{ClientCommand, NetCommands, NetHandlerApp};

use super::{QuestEvent, QuestLog};

mod readiness;
use readiness::HelloReadiness;

#[derive(Resource, Clone)]
pub(crate) struct ExtraQuestLog {
    capacity: u8,
    rows: [QuestSlotView; EXTRA_SLOTS],
    owner: Option<u64>,
    enabled: bool,
    readiness: HelloReadiness,
}

impl Default for ExtraQuestLog {
    fn default() -> Self {
        Self {
            capacity: FIRST_EXTRA_SLOT,
            rows: [QuestSlotView::default(); EXTRA_SLOTS],
            owner: None,
            enabled: false,
            readiness: HelloReadiness::default(),
        }
    }
}

impl ExtraQuestLog {
    /// Ownership starts at Connected; the native login prelude precedes its one quest hello
    /// (0x1406a4092..0x1406a40ee, then 0x1406a4890). Local-only settings have no imports to wait on.
    fn begin(&mut self, owner: u64, profile: bool, offline: bool, tutorial_ready: bool) {
        if self.owner == Some(owner) {
            if tutorial_ready {
                self.readiness.tutorial_observed();
            }
            return;
        }
        *self = Self {
            owner: Some(owner),
            enabled: profile && !offline,
            ..Default::default()
        };
        if tutorial_ready {
            self.readiness.tutorial_observed();
        }
    }

    fn note_prelude(&mut self, event: &SessionEvent) -> Option<ClientCommand> {
        if !self.enabled || self.owner.is_none() {
            return None;
        }
        match event {
            SessionEvent::TutorialFlags(_) => self.readiness.tutorial_observed(),
            SessionEvent::AccountDataMd5(_) | SessionEvent::AccountDataMd5Observed => {
                self.readiness.account_data_observed()
            }
            _ => return None,
        }
        self.take_hello()
    }

    fn take_hello(&mut self) -> Option<ClientCommand> {
        if !self.enabled || !self.readiness.take_hello() {
            return None;
        }
        Some(ClientCommand::KeldurnExtension {
            channel: CHANNEL,
            kind: HELLO_KIND,
            payload: HELLO_PAYLOAD.to_vec(),
        })
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn for_owner(&self, owner: u64) -> Option<&Self> {
        (self.enabled && self.owner == Some(owner)).then_some(self)
    }

    pub(crate) fn view(&self, stock: &ObjectFields) -> QuestLogSlotsView {
        QuestLogSlotsView::extended(super::slot_views(stock), self.rows, self.capacity)
            .expect("ExtraQuestLog only accepts a validated capacity")
    }

    fn apply(&mut self, message: &KeldurnExtraQuestMessage) -> bool {
        let capacity = message.capacity();
        if !self.enabled || !(FIRST_EXTRA_SLOT..=MAX_CAPACITY).contains(&capacity) {
            return false;
        }
        // The public typed messages can also be constructed by a harness: validate every row
        // before changing anything, just as the wire decoder does.
        match message {
            KeldurnExtraQuestMessage::Snapshot { records, .. }
                if records
                    .iter()
                    .enumerate()
                    .any(|(i, row)| usize::from(row.slot) != usize::from(FIRST_EXTRA_SLOT) + i) =>
            {
                return false
            }
            KeldurnExtraQuestMessage::Update { record, .. }
                if !(FIRST_EXTRA_SLOT..MAX_CAPACITY).contains(&record.slot) =>
            {
                return false
            }
            _ => {}
        }
        let old = (self.capacity, self.rows);
        self.capacity = capacity;
        match message {
            KeldurnExtraQuestMessage::Snapshot { records, .. } => {
                self.rows = std::array::from_fn(|i| row_view(records[i]));
            }
            KeldurnExtraQuestMessage::Update { record, .. } => {
                self.rows[usize::from(record.slot - FIRST_EXTRA_SLOT)] = row_view(*record);
            }
            KeldurnExtraQuestMessage::Capacity { .. } => {}
        }
        old != (self.capacity, self.rows)
    }
}

fn row_view(row: KeldurnExtraQuestRecord) -> QuestSlotView {
    QuestSlotView {
        quest_id: row.quest.quest_id,
        counters: row.quest.counters,
        state: row.quest.state,
        timer: row.quest.timer,
    }
}

/// The one merged reader for app-side log scans and the Lua live provider.
pub(crate) fn unified_slots(
    stock: &ObjectFields,
    extra: Option<&ExtraQuestLog>,
) -> QuestLogSlotsView {
    extra.map_or_else(
        || super::slot_views(stock).into(),
        |extra| extra.view(stock),
    )
}

pub(super) fn register(app: &mut App) {
    use SessionEventKind as K;
    app.init_resource::<ExtraQuestLog>()
        .net_handler(K::Connected, on_connected)
        .net_handler(K::TutorialFlags, on_prelude)
        .net_handler(K::AccountDataMd5, on_prelude)
        .net_handler(K::AccountDataMd5Observed, on_prelude)
        .net_handler(K::KeldurnExtension, on_extension)
        .net_handler(K::LoggedOut, on_end)
        .net_handler(K::Disconnected, on_end)
        .net_handler(K::CharacterLoginFailed, on_end);
}

fn on_connected(
    In(event): In<SessionEvent>,
    mut extra: ResMut<ExtraQuestLog>,
    commands: Res<NetCommands>,
    offline: Option<Res<crate::net::NetOffline>>,
) {
    let SessionEvent::Connected {
        self_guid,
        tutorial_flags,
        ..
    } = event
    else {
        return;
    };
    let profile = std::env::var("KELDURN_EXTENSIONS").is_ok_and(|v| v == "1");
    let offline = offline.is_some() || crate::run_mode::keldurn_offline();
    extra.begin(self_guid, profile, offline, tutorial_flags.is_some());
    if !offline {
        queue_hello(&commands, extra.take_hello());
    }
}

fn on_prelude(
    In(event): In<SessionEvent>,
    mut extra: ResMut<ExtraQuestLog>,
    commands: Res<NetCommands>,
    offline: Option<Res<crate::net::NetOffline>>,
) {
    if !matches!(
        event,
        SessionEvent::TutorialFlags(_)
            | SessionEvent::AccountDataMd5(_)
            | SessionEvent::AccountDataMd5Observed
    ) {
        return;
    }
    if offline.is_some() || crate::run_mode::keldurn_offline() {
        return;
    }
    queue_hello(&commands, extra.note_prelude(&event));
}

fn queue_hello(commands: &NetCommands, hello: Option<ClientCommand>) {
    if hello.is_some_and(|hello| commands.0.send(hello).is_ok()) {
        info!(target: "keldurn::quests", "quest hello QUEUED");
    }
}

fn on_end(In(event): In<SessionEvent>, world: &mut World) {
    if !matches!(
        event,
        SessionEvent::LoggedOut
            | SessionEvent::Disconnected { .. }
            | SessionEvent::CharacterLoginFailed { .. }
    ) {
        return;
    }
    let changed = {
        let mut extra = world.resource_mut::<ExtraQuestLog>();
        let changed =
            extra.capacity != FIRST_EXTRA_SLOT || extra.rows.iter().any(|r| r.quest_id != 0);
        extra.reset();
        changed
    };
    if !changed
        || world
            .get_non_send_resource::<benilla_ui::script::UiScript>()
            .is_none()
    {
        return;
    }
    let stock = world
        .query_filtered::<&crate::net::ObjectStore, With<crate::net::SelfPlayer>>()
        .iter(world)
        .next()
        .map(|s| super::slot_views(&s.0))
        .unwrap_or_default();
    // A queued QuestEvent could be erased by the stock cache's independent end handler.
    // Seat the fallback and publish this edge immediately, with no overlay borrow held.
    crate::script_calls::with_hosted_vm(world, |script| {
        if let Some(script) = script {
            script.set_quest_slots(stock);
            script.quest_log_changed();
        }
    });
}

fn on_extension(In(event): In<SessionEvent>, world: &mut World) {
    let SessionEvent::KeldurnExtension(extension) = event else {
        return;
    };
    let Some(envelope) = extension.envelope() else {
        return;
    };
    let message = match KeldurnExtraQuestMessage::decode(envelope) {
        Ok(Some(message)) => message,
        Ok(None) => return,
        Err(error) => {
            warn!("quest log: ignoring malformed Keldurn extension: {error}");
            return;
        }
    };
    let changed = {
        let mut extra = world.resource_mut::<ExtraQuestLog>();
        if !extra.enabled || extra.owner.is_none() {
            return;
        }
        // Decode has validated the complete message. Report capability even when the first
        // valid response is the unchanged stock capacity, without logging any quest contents.
        let capacity = message.capacity();
        let form = match &message {
            KeldurnExtraQuestMessage::Snapshot { .. } => "snapshot",
            KeldurnExtraQuestMessage::Update { .. } => "update",
            KeldurnExtraQuestMessage::Capacity { .. } => "capacity only",
        };
        info!(target: "keldurn::quests", capacity, form, "valid capability received");
        extra.apply(&message)
    };
    if !changed {
        return;
    }
    if let Some(mut giver) = world.get_resource_mut::<crate::ui_quest::QuestGiver>() {
        giver.bump_reask();
    }
    world
        .resource_mut::<QuestLog>()
        .ready(QuestEvent::ExtraChanged);
}

#[cfg(test)]
mod tests;
