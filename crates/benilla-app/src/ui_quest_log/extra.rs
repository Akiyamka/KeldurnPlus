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

#[derive(Resource, Clone)]
pub(crate) struct ExtraQuestLog {
    capacity: u8,
    rows: [QuestSlotView; EXTRA_SLOTS],
    owner: Option<u64>,
    enabled: bool,
}

impl Default for ExtraQuestLog {
    fn default() -> Self {
        Self {
            capacity: FIRST_EXTRA_SLOT,
            rows: [QuestSlotView::default(); EXTRA_SLOTS],
            owner: None,
            enabled: false,
        }
    }
}

impl ExtraQuestLog {
    /// One hello per character session. A repeated Connected for that character is harmless;
    /// the ordinary end events clear the owner before a later login of the same character.
    fn begin(&mut self, owner: u64, profile: bool, offline: bool) -> Option<ClientCommand> {
        if self.owner == Some(owner) {
            return None;
        }
        let enabled = profile && !offline;
        *self = Self {
            owner: Some(owner),
            enabled,
            ..Default::default()
        };
        enabled.then(|| ClientCommand::KeldurnExtension {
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
    let SessionEvent::Connected { self_guid, .. } = event else {
        return;
    };
    let profile = std::env::var("KELDURN_EXTENSIONS").is_ok_and(|v| v == "1");
    let offline = offline.is_some() || crate::run_mode::keldurn_offline();
    if let Some(hello) = extra.begin(self_guid, profile, offline) {
        let _ = commands.0.send(hello);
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
    if !world.resource_mut::<ExtraQuestLog>().apply(&message) {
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
