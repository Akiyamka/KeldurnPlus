//! Keldurn guild vault, channel 6 of the `KLDN` extension envelope.
//!
//! The browser client announces channel 6 with `KLDN 01 06 00` right after world entry; only then
//! does the server answer a vault `CMSG_GAMEOBJ_USE` with vault state instead of the "open the
//! vault in a web browser" system line. A state while the window is closed opens it; every
//! accepted change brings a fresh state with a higher revision. Closing sends `KLDN 01 06 09`.
//! Every channel 6 packet is logged in hex, since part of the layout is still unsettled.
//! Protocol notes: `keldurn-analysis/guild-vault/PROTOCOL.md` in the workspace.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use benilla_protocol::messages::keldurn::vault::{
    self, Log, Message, Pos, Request, Settings, Stamp, TabRights, VaultState, CHANNEL,
};
use benilla_protocol::{SessionEvent, SessionEventKind};
use benilla_ui::script::keldurn_vault::{
    LogLineView, LogView, RankView, RefusalView, RightsView, VaultIntent, VaultItemView,
    VaultSnapshot, VaultTabView,
};
use benilla_ui::script::{ContainerMove, UiScript};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::net::{ClientCommand, NetCommands, NetHandlerApp, NetOffline, SelfPlayer};

/// Our choice, not the server's: walking this far (yards) from where the window opened closes
/// it, as the stock client closes its NPC windows once the player walks off.
const WALK_AWAY_YARDS: f32 = 10.0;

/// Our choice: how long a change waits for the server's answer (a fresh state, or a kind 4
/// refusal) before the next queued one goes out anyway.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct GuildVaultPlugin;

impl Plugin for GuildVaultPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VaultSession>()
            .net_handler(SessionEventKind::Connected, on_connected)
            .net_handler(SessionEventKind::LoggedOut, on_end)
            .net_handler(SessionEventKind::Disconnected, on_end)
            .net_handler(SessionEventKind::CharacterLoginFailed, on_end)
            .net_handler(SessionEventKind::TutorialFlags, on_world_entry)
            .net_handler(SessionEventKind::KeldurnExtension, on_extension)
            .add_systems(Update, update_vault.in_set(crate::ui_script::UiFeed));
    }
}

/// A change to the vault, stamped with the current revision only when it is sent: the server
/// checks the revision, so changes go out one at a time, each after the previous one's state.
/// The browser client does the same: its two recorded kind 7 requests are 150 ms apart, the
/// state for the first in between.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Deposit {
        from: Pos,
        to: Pos,
        item_guid_low: u32,
    },
    Withdraw {
        from: Pos,
        to: Option<Pos>,
        item_guid_low: u32,
    },
    DepositMoney(u32),
    WithdrawMoney(u32),
    Rename {
        tab: u8,
        icon: u8,
        name: String,
    },
    Rights {
        rank: u8,
        tab: u8,
        rights: TabRights,
    },
    BuyTab,
    /// Vault slot to vault slot, which neither the server nor the browser client offers: withdraw
    /// into the free bag slot `via`, then, once the state confirms the item left the vault,
    /// deposit it from there (queued as the next change). This costs two log entries, and the
    /// withdrawal counts against the rank's daily item limit.
    VaultMove {
        from: Pos,
        to: Pos,
        via: Pos,
        item_guid_low: u32,
    },
    /// From the player's bank, which the server does not take from (live: code 0x07 for
    /// 255/54): the stock item move into the free bag slot `via` (Lua bag, 1-based slot), then,
    /// once the item shows in that slot, the deposit from it (`via_pos` in wire numbering).
    BankDeposit {
        src: (i64, u32),
        via: (i64, u32),
        via_pos: Pos,
        to: Pos,
        item_guid: u64,
    },
}

/// The gap between the server's answer to one change and the next change, matching the browser
/// client's pacing: its recorded changes are about 150 ms apart. A kind 7 sent 30 µs after the
/// previous answer was refused live (code 0x0d) with values the browser saves without error.
const PACING: Duration = Duration::from_millis(200);

/// Error 0x07: the item is no longer in the vault (live).
const ITEM_GONE: u8 = 0x07;

fn refusal_text(code: u8) -> String {
    match code {
        0x07 => "That item is no longer in the vault.".into(),
        _ => format!("The vault refused that (code 0x{code:02x})."),
    }
}

impl Change {
    /// The vault item a withdrawal moves, which must still be in the vault when it goes out.
    fn vault_item(&self) -> Option<u32> {
        match self {
            Self::Withdraw { item_guid_low, .. } | Self::VaultMove { item_guid_low, .. } => {
                Some(*item_guid_low)
            }
            _ => None,
        }
    }

    /// The vault request that starts the change; `None` for the bank move, which is the stock
    /// item move and is answered by the inventory, not by the vault.
    fn request(&self, stamp: Stamp) -> Option<Request> {
        Some(match self.clone() {
            Self::Deposit {
                from,
                to,
                item_guid_low,
            } => Request::Deposit {
                stamp,
                from,
                to,
                item_guid_low,
                count: 0,
            },
            Self::Withdraw {
                from,
                to,
                item_guid_low,
            } => Request::Withdraw {
                stamp,
                from,
                to,
                item_guid_low,
                count: 0,
            },
            Self::DepositMoney(copper) => Request::DepositMoney(stamp, copper),
            Self::WithdrawMoney(copper) => Request::WithdrawMoney(stamp, copper),
            Self::Rename { tab, icon, name } => Request::RenameTab {
                stamp,
                tab,
                icon,
                name,
            },
            Self::Rights { rank, tab, rights } => Request::SetRights {
                stamp,
                rank,
                tab,
                rights,
            },
            Self::BuyTab => Request::BuyTab(stamp),
            Self::VaultMove {
                from,
                via,
                item_guid_low,
                ..
            } => Request::Withdraw {
                stamp,
                from,
                to: Some(via),
                item_guid_low,
                count: 0,
            },
            Self::BankDeposit { .. } => return None,
        })
    }
}

#[derive(Resource, Default)]
pub(crate) struct VaultSession {
    connected: bool,
    hello_sent: bool,
    open: bool,
    state: Option<VaultState>,
    settings: Option<Settings>,
    log: Option<Log>,
    queue: VecDeque<Change>,
    /// The change in flight, the revision it was stamped with, and when it went out.
    awaiting: Option<(Change, u64, Instant)>,
    /// When the last change was answered; the next one waits [`PACING`] after it.
    answered_at: Option<Instant>,
    /// Rank settings the server refused, with the values asked for and the code.
    refusals: Vec<RefusalView>,
    /// Whether the server takes a withdrawal into a chosen bag slot: unknown until the first
    /// one this session is answered. Accepted live; a refusal would be remembered, and later
    /// drops would go to any free slot without asking again.
    bag_slot_withdrawals: Option<bool>,
    /// Where the player stood when the window opened; set on the first frame it is open.
    anchor: Option<Vec3>,
    generation: u64,
    dirty: bool,
    notice: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn rights_view(r: &TabRights) -> RightsView {
    RightsView {
        state: r.state,
        items_per_day: r.items_per_day,
        copper_per_day: r.copper_per_day,
    }
}

impl VaultSession {
    fn changed(&mut self) {
        self.generation += 1;
        self.dirty = true;
    }

    fn send(&self, net: &NetCommands, request: &Request) -> bool {
        let (kind, payload) = request.encode();
        info!("guild vault: request kind {kind}: {}", hex(&payload));
        net.0
            .send(ClientCommand::KeldurnExtension {
                channel: CHANNEL,
                kind,
                payload,
            })
            .is_ok()
    }

    /// Send the next queued change when none is in flight and the pacing gap has passed; the
    /// frame update calls it again until the queue is empty.
    fn pump(&mut self, net: &NetCommands, now: Instant) {
        if self.awaiting.is_some() || !self.open {
            return;
        }
        if self
            .answered_at
            .is_some_and(|at| now.saturating_duration_since(at) < PACING)
        {
            return;
        }
        let Some(stamp) = self.state.as_ref().map(|s| s.stamp) else {
            return;
        };
        let Some(change) = self.queue.pop_front() else {
            return;
        };
        let sent = match change.request(stamp) {
            Some(request) => self.send(net, &request),
            None => {
                if let Change::BankDeposit { src, via, .. } = &change {
                    info!("guild vault: moving bank item {src:?} into bag slot {via:?}");
                    crate::ui_items::send_container_move(
                        net,
                        ContainerMove {
                            src_bag: src.0,
                            src_slot: src.1,
                            dst_bag: via.0,
                            dst_slot: via.1,
                            count: None,
                        },
                    );
                }
                true
            }
        };
        if sent {
            self.awaiting = Some((change, stamp.revision, now));
        } else {
            self.queue.clear();
            self.notice = Some("The game connection is unavailable.".into());
            self.changed();
        }
    }

    /// One user action, one request: a change identical to one queued or in flight is dropped.
    fn enqueue(&mut self, change: Change, net: &NetCommands, now: Instant) {
        if self.queue.contains(&change)
            || self
                .awaiting
                .as_ref()
                .is_some_and(|(sent, ..)| *sent == change)
        {
            info!("guild vault: dropped a repeat of a change already on its way");
            return;
        }
        self.queue.push_back(change);
        self.pump(net, now);
    }

    /// A refusal (kind 4) answers the change in flight: drop it, say why, and go on. A two-step
    /// change refused at its first step never sends its second.
    fn on_error(&mut self, code: u8, net: &NetCommands, now: Instant) {
        // The bank move is answered by the inventory; a refusal now belongs to nothing in flight.
        if matches!(self.awaiting, Some((Change::BankDeposit { .. }, ..))) {
            self.notice = Some(refusal_text(code));
            self.changed();
            return;
        }
        let refused = self.awaiting.take().map(|(change, ..)| change);
        self.answered_at = Some(now);
        warn!("guild vault: refused with code 0x{code:02x}: {refused:?}");
        match refused {
            // A refused withdrawal into a bag slot: remember it for the session and take the
            // item out to wherever there is room, without a message.
            Some(Change::Withdraw {
                from,
                to: Some(_),
                item_guid_low,
            }) if code != ITEM_GONE => {
                self.bag_slot_withdrawals = Some(false);
                self.queue.push_front(Change::Withdraw {
                    from,
                    to: None,
                    item_guid_low,
                });
                self.pump(net, now);
                return;
            }
            Some(Change::Rights { rank, tab, rights }) => {
                self.refusals.retain(|r| (r.rank, r.tab) != (rank, tab));
                self.refusals.push(RefusalView {
                    rank,
                    tab,
                    rights: rights_view(&rights),
                    code,
                });
                self.notice = Some(format!(
                    "The vault refused a rank setting (code 0x{code:02x}); see Options."
                ));
            }
            _ => self.notice = Some(refusal_text(code)),
        }
        self.changed();
        self.pump(net, now);
    }

    fn close(&mut self, net: &NetCommands) {
        if !self.open {
            return;
        }
        self.send(net, &Request::Close);
        info!("guild vault: closed");
        self.open = false;
        self.anchor = None;
        self.notice = None;
        self.queue.clear();
        self.awaiting = None;
        self.refusals.clear();
        self.changed();
    }

    fn on_state(&mut self, vault: VaultState, net: &NetCommands, now: Instant) {
        if !self.open {
            info!("guild vault: opened");
            self.open = true;
            self.anchor = None;
            self.log = None;
        }
        let mut keep_notice = false;
        let present = |guid: u32| {
            vault
                .tabs
                .iter()
                .any(|t| t.items.iter().any(|i| i.item_guid_low == guid))
        };
        let answered = self.awaiting.as_ref().is_some_and(|(change, sent, _)| {
            !matches!(change, Change::BankDeposit { .. }) && vault.stamp.revision > *sent
        });
        if answered {
            self.answered_at = Some(now);
            match self.awaiting.take() {
                // The first half of a vault-to-vault move: the deposit follows only once the item
                // has left the vault.
                Some((
                    Change::VaultMove {
                        to,
                        via,
                        item_guid_low,
                        ..
                    },
                    ..,
                )) => {
                    if present(item_guid_low) {
                        self.notice =
                            Some("The item did not leave the vault; the move stopped.".into());
                        keep_notice = true;
                    } else {
                        self.bag_slot_withdrawals = Some(true);
                        self.queue.push_front(Change::Deposit {
                            from: via,
                            to,
                            item_guid_low,
                        });
                    }
                }
                // An accepted setting clears its earlier refusal.
                Some((Change::Rights { rank, tab, .. }, ..)) => {
                    self.refusals.retain(|r| (r.rank, r.tab) != (rank, tab));
                    keep_notice = !self.refusals.is_empty();
                }
                Some((Change::Withdraw { to: Some(_), .. }, ..)) => {
                    self.bag_slot_withdrawals = Some(true);
                }
                _ => {}
            }
        }
        // A queued withdrawal of an item the vault no longer holds would only be refused.
        let before = self.queue.len();
        self.queue.retain(|c| c.vault_item().is_none_or(&present));
        if self.queue.len() != before {
            info!("guild vault: dropped queued withdrawals of items no longer in the vault");
        }
        self.state = Some(vault);
        if !keep_notice {
            self.notice = None;
        }
        self.changed();
        self.pump(net, now);
    }

    /// The bag slot a bank move waits on, while one is in flight.
    fn bank_wait_slot(&self) -> Option<(i64, u32)> {
        match &self.awaiting {
            Some((Change::BankDeposit { via, .. }, ..)) => Some(*via),
            _ => None,
        }
    }

    /// The guid now in the bank move's bag slot: once it is the moved item, the deposit from
    /// that slot goes next.
    fn on_bag_slot(&mut self, at_via: Option<u64>, net: &NetCommands, now: Instant) {
        let arrived = matches!(&self.awaiting,
            Some((Change::BankDeposit { item_guid, .. }, ..)) if at_via == Some(*item_guid));
        if !arrived {
            return;
        }
        if let Some((
            Change::BankDeposit {
                via_pos,
                to,
                item_guid,
                ..
            },
            ..,
        )) = self.awaiting.take()
        {
            self.answered_at = Some(now);
            self.queue.push_front(Change::Deposit {
                from: via_pos,
                to,
                item_guid_low: item_guid as u32,
            });
            self.pump(net, now);
        }
    }

    /// A change unanswered for [`ANSWER_TIMEOUT`] is dropped; a two-step change stops there.
    fn check_timeout(&mut self, net: &NetCommands, now: Instant) {
        let late = self
            .awaiting
            .as_ref()
            .is_some_and(|(.., at)| now.saturating_duration_since(*at) > ANSWER_TIMEOUT);
        if !late {
            return;
        }
        let change = self.awaiting.take().map(|(change, ..)| change);
        warn!("guild vault: no answer for {change:?}");
        self.notice = Some(
            match change {
                Some(Change::BankDeposit { .. }) => "The item did not reach your bags.",
                Some(Change::VaultMove { .. }) => "The vault did not answer; the move stopped.",
                _ => "The server did not answer the last change.",
            }
            .into(),
        );
        self.changed();
        self.pump(net, now);
    }

    fn snapshot(&self) -> VaultSnapshot {
        let Some(state) = self.state.as_ref().filter(|_| self.open) else {
            return VaultSnapshot {
                generation: self.generation,
                open: self.open,
                notice: self.notice.clone(),
                ..Default::default()
            };
        };
        VaultSnapshot {
            generation: self.generation,
            open: true,
            money: state.money,
            tab_price: state.tab_price(),
            tabs: state
                .tabs
                .iter()
                .map(|tab| VaultTabView {
                    name: tab.name.clone(),
                    icon: tab.icon,
                    items: tab
                        .items
                        .iter()
                        .map(|item| VaultItemView {
                            slot: item.slot,
                            entry: item.entry,
                            count: item.count,
                        })
                        .collect(),
                })
                .collect(),
            ranks: self.settings.as_ref().map(|settings| {
                settings
                    .ranks
                    .iter()
                    .map(|rank| RankView {
                        rank: rank.rank,
                        tabs: rank.tabs.each_ref().map(rights_view),
                        money: rights_view(&rank.money),
                    })
                    .collect()
            }),
            log: self.log.as_ref().map(|log| LogView {
                tab: log.tab,
                lines: log
                    .entries
                    .iter()
                    .map(|entry| {
                        let moved = entry.item_move();
                        LogLineView {
                            time: entry.time,
                            player: entry.player.clone(),
                            kind: entry.kind,
                            entry: moved.map_or(0, |m| m.entry),
                            count: moved.map_or(0, |m| m.count),
                            // The player's side is tab 0xff.
                            deposit: moved.is_some_and(|m| m.from.0 == 0xff),
                            copper: entry.copper(),
                            raw: hex(&entry.payload),
                        }
                    })
                    .collect(),
            }),
            refusals: self.refusals.clone(),
            notice: self.notice.clone(),
        }
    }
}

fn on_connected(
    In(event): In<SessionEvent>,
    mut state: ResMut<VaultSession>,
    net: Res<NetCommands>,
    offline: Option<Res<NetOffline>>,
) {
    if let SessionEvent::Connected { tutorial_flags, .. } = event {
        let generation = state.generation + 1;
        *state = VaultSession {
            connected: true,
            generation,
            dirty: true,
            ..Default::default()
        };
        // Flags that came during the handshake ride on Connected; no TutorialFlags event follows.
        if tutorial_flags.is_some() {
            send_hello(&mut state, &net, offline.is_some());
        }
    }
}

fn on_end(In(_event): In<SessionEvent>, mut state: ResMut<VaultSession>) {
    let generation = state.generation + 1;
    *state = VaultSession {
        generation,
        dirty: true,
        ..Default::default()
    };
}

/// `SMSG_TUTORIAL_FLAGS` arrives once per character login, in the same burst after which the
/// browser client sends its extension hellos.
fn on_world_entry(
    In(event): In<SessionEvent>,
    mut state: ResMut<VaultSession>,
    net: Res<NetCommands>,
    offline: Option<Res<NetOffline>>,
) {
    if matches!(event, SessionEvent::TutorialFlags(_)) {
        send_hello(&mut state, &net, offline.is_some());
    }
}

/// The channel 6 hello, once per character login and never offline.
fn send_hello(state: &mut VaultSession, net: &NetCommands, offline: bool) {
    if !state.connected || state.hello_sent || offline || crate::run_mode::keldurn_offline() {
        return;
    }
    if state.send(net, &Request::Hello) {
        state.hello_sent = true;
        info!("guild vault: sent channel 6 hello");
    }
}

fn on_extension(
    In(event): In<SessionEvent>,
    mut state: ResMut<VaultSession>,
    net: Res<NetCommands>,
) {
    let SessionEvent::KeldurnExtension(extension) = event else {
        return;
    };
    let Some(envelope) = extension.envelope().filter(|e| e.channel == CHANNEL) else {
        return;
    };
    info!(
        "guild vault: kind {} ({} bytes): {}",
        envelope.kind,
        envelope.payload.len(),
        hex(envelope.payload)
    );
    match vault::decode(envelope.kind, envelope.payload) {
        Some(Message::State(vault)) => state.on_state(vault, &net, Instant::now()),
        Some(Message::Settings(settings)) => {
            state.settings = Some(settings);
            state.changed();
        }
        Some(Message::Log(log)) => {
            state.log = Some(log);
            state.changed();
        }
        Some(Message::Error(code)) => state.on_error(code, &net, Instant::now()),
        Some(Message::HelloAck(_)) => {}
        None if envelope.kind == 1 => {
            warn!("guild vault: state in a layout this client does not read yet");
            state.open = true;
            state.state = None;
            state.notice = Some("The vault sent data this client cannot read yet.".into());
            state.changed();
        }
        None => warn!(
            "guild vault: kind {} in a layout this client does not read yet",
            envelope.kind
        ),
    }
}

fn update_vault(
    mut state: ResMut<VaultSession>,
    net: Res<NetCommands>,
    me: Query<&Transform, With<SelfPlayer>>,
    stores: Query<&crate::net::ObjectStore, With<SelfPlayer>>,
    objects: crate::net::Objects,
    script: Option<NonSend<UiScript>>,
) {
    let now = Instant::now();
    if state.open {
        if let Ok(at) = me.single() {
            match state.anchor {
                None => state.anchor = Some(at.translation),
                Some(anchor) if anchor.distance(at.translation) > WALK_AWAY_YARDS => {
                    state.close(&net);
                }
                Some(_) => {}
            }
        }
    }
    if let Some((bag, slot)) = state.bank_wait_slot() {
        let slot0 = u8::try_from(slot.saturating_sub(1)).unwrap_or(u8::MAX);
        let at = stores
            .single()
            .ok()
            .and_then(|store| crate::ui_items::slot_guid(&store.0, bag, slot0, &objects));
        state.on_bag_slot(at, &net, now);
    }
    state.check_timeout(&net, now);
    if state.awaiting.is_none() && !state.queue.is_empty() {
        state.pump(&net, now);
    }
    if !state.dirty {
        return;
    }
    if let Some(script) = script {
        script.set_vault_snapshot(state.snapshot());
        state.dirty = false;
    }
}

const NEED_BAG_SLOT: &str = "You need a free bag slot for that.";

/// A slot in the bags the player carries (backpack 0, bags 1..4), in wire numbering: the only
/// place the server deposits from.
fn carried_pos((bag, slot): (i64, u32)) -> Option<Pos> {
    (0..=4)
        .contains(&bag)
        .then(|| crate::ui_items::wire_pos(bag, slot))
        .flatten()
}

#[derive(SystemParam)]
pub(crate) struct VaultSteps<'w, 's> {
    state: Option<ResMut<'w, VaultSession>>,
    net: Option<Res<'w, NetCommands>>,
    me: Query<'w, 's, &'static crate::net::ObjectStore, With<SelfPlayer>>,
    objects: crate::net::Objects<'w, 's>,
}

impl VaultSteps<'_, '_> {
    pub(crate) fn apply(&mut self, intent: VaultIntent) {
        let (Some(state), Some(net)) = (&mut self.state, &self.net) else {
            return;
        };
        if !state.open {
            return;
        }
        let now = Instant::now();
        let change = match intent {
            VaultIntent::Close => {
                state.close(net);
                return;
            }
            VaultIntent::RequestSettings => {
                state.send(net, &Request::RequestSettings);
                return;
            }
            VaultIntent::RequestLog(tab) => {
                state.send(net, &Request::RequestLog(tab));
                return;
            }
            VaultIntent::Deposit {
                bag,
                slot,
                tab,
                vault_slot,
                via,
            } => {
                let Some(from) = crate::ui_items::wire_pos(bag, slot) else {
                    return;
                };
                let banked = bag == crate::ui_items::BANK_CONTAINER || (5..=10).contains(&bag);
                let slot0 = u8::try_from(slot.saturating_sub(1)).unwrap_or(u8::MAX);
                let Some(guid) = self.me.single().ok().and_then(|store| {
                    crate::ui_items::slot_guid(&store.0, bag, slot0, &self.objects)
                }) else {
                    state.notice = Some("That bag slot is empty.".into());
                    state.changed();
                    return;
                };
                if banked {
                    let Some((via, via_pos)) = via.and_then(|v| Some((v, carried_pos(v)?))) else {
                        state.notice = Some(NEED_BAG_SLOT.into());
                        state.changed();
                        return;
                    };
                    Change::BankDeposit {
                        src: (bag, slot),
                        via,
                        via_pos,
                        to: (tab, vault_slot),
                        item_guid: guid,
                    }
                } else {
                    Change::Deposit {
                        from,
                        to: (tab, vault_slot),
                        item_guid_low: guid as u32,
                    }
                }
            }
            VaultIntent::Move { from, to, via } => {
                let Some(via) = carried_pos(via) else {
                    state.notice = Some(NEED_BAG_SLOT.into());
                    state.changed();
                    return;
                };
                let Some(vault) = state.state.as_ref() else {
                    return;
                };
                let at = |pos: (u8, u8)| {
                    vault
                        .tabs
                        .get(usize::from(pos.0))
                        .and_then(|t| t.items.iter().find(|i| i.slot == pos.1))
                };
                let Some(item) = at(from) else {
                    return;
                };
                if at(to).is_some() {
                    state.notice = Some("That vault slot is taken.".into());
                    state.changed();
                    return;
                }
                Change::VaultMove {
                    from,
                    to,
                    via,
                    item_guid_low: item.item_guid_low,
                }
            }
            VaultIntent::Withdraw {
                tab,
                vault_slot,
                bag_slot,
            } => {
                let to = match bag_slot {
                    Some(_) if state.bag_slot_withdrawals == Some(false) => None,
                    None => None,
                    Some((bag, slot)) => match crate::ui_items::wire_pos(bag, slot) {
                        Some(pos) => Some(pos),
                        None => return,
                    },
                };
                let Some(item) = state
                    .state
                    .as_ref()
                    .and_then(|s| s.tabs.get(usize::from(tab)))
                    .and_then(|t| t.items.iter().find(|i| i.slot == vault_slot))
                else {
                    return;
                };
                Change::Withdraw {
                    from: (tab, vault_slot),
                    to,
                    item_guid_low: item.item_guid_low,
                }
            }
            VaultIntent::DepositMoney(copper) => Change::DepositMoney(copper),
            VaultIntent::WithdrawMoney(copper) => Change::WithdrawMoney(copper),
            VaultIntent::RenameTab { tab, icon, name } => Change::Rename { tab, icon, name },
            VaultIntent::SetRights {
                rank,
                tab,
                state: flags,
                items_per_day,
                copper_per_day,
            } => Change::Rights {
                rank,
                tab,
                rights: TabRights {
                    state: flags,
                    items_per_day,
                    copper_per_day,
                },
            },
            VaultIntent::BuyTab => Change::BuyTab,
        };
        state.enqueue(change, net, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use benilla_protocol::messages::keldurn::vault::{VaultItem, VaultTab};

    fn state(revision: u64) -> VaultState {
        VaultState {
            stamp: Stamp {
                guild_id: 0x0001_641c,
                revision,
            },
            money: 42,
            header: [0; 16],
            tabs: vec![VaultTab {
                name: "Main".into(),
                icon: 0,
                unknown: 0,
                items: vec![VaultItem {
                    slot: 3,
                    item_guid_low: 0x010f_88ee,
                    entry: 12210,
                    count: 5,
                    unknown: [0; 8],
                    text_a: String::new(),
                    text_b: String::new(),
                }],
            }],
        }
    }

    fn sent(rx: &crossbeam_channel::Receiver<ClientCommand>) -> Vec<(u8, Vec<u8>)> {
        rx.try_iter()
            .filter_map(|c| match c {
                ClientCommand::KeldurnExtension {
                    channel: 6,
                    kind,
                    payload,
                } => Some((kind, payload)),
                _ => None,
            })
            .collect()
    }

    /// One hello per character login: on the in-world flags, or on Connected when the flags came
    /// during the handshake and no TutorialFlags event follows.
    #[test]
    fn hello_goes_once_per_login_whichever_way_the_flags_come() {
        use bevy::ecs::system::RunSystemOnce;
        let connected = |tutorial_flags: Option<Vec<u8>>| SessionEvent::Connected {
            self_guid: 42,
            name: "Fixture".to_owned(),
            billing: Default::default(),
            tutorial_flags,
            addon_info: None,
        };
        let mut world = World::new();
        let (tx, rx) = crossbeam_channel::unbounded();
        world.insert_resource(NetCommands(tx));
        world.init_resource::<VaultSession>();

        world
            .run_system_once_with(on_connected, connected(Some(vec![0; 32])))
            .unwrap();
        assert_eq!(sent(&rx), vec![(0, vec![])], "flags rode on Connected");
        world
            .run_system_once_with(on_world_entry, SessionEvent::TutorialFlags(vec![0; 32]))
            .unwrap();
        assert!(sent(&rx).is_empty(), "never a second hello");

        world
            .run_system_once_with(on_end, SessionEvent::LoggedOut)
            .unwrap();
        world
            .run_system_once_with(on_connected, connected(None))
            .unwrap();
        assert!(sent(&rx).is_empty(), "waits for the in-world flags");
        world
            .run_system_once_with(on_world_entry, SessionEvent::TutorialFlags(vec![0; 32]))
            .unwrap();
        assert_eq!(
            sent(&rx),
            vec![(0, vec![])],
            "the next login says hello again"
        );

        world.insert_resource(NetOffline);
        world
            .run_system_once_with(on_end, SessionEvent::LoggedOut)
            .unwrap();
        world
            .run_system_once_with(on_connected, connected(Some(vec![0; 32])))
            .unwrap();
        assert!(sent(&rx).is_empty(), "never offline");
    }

    #[test]
    fn snapshot_follows_open_state_and_close_sends_once() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let net = NetCommands(tx);
        let mut session = VaultSession {
            open: true,
            state: Some(state(7)),
            ..Default::default()
        };
        let snap = session.snapshot();
        assert!(snap.open);
        assert_eq!(snap.money, 42);
        assert_eq!(snap.tabs[0].items[0].slot, 3);
        let before = session.generation;
        session.close(&net);
        session.close(&net);
        assert!(!session.snapshot().open);
        assert!(session.generation > before);
        assert_eq!(sent(&rx), vec![(9, vec![])]);
    }

    /// Changes go out one at a time, each stamped with the revision of the state that answered
    /// the one before.
    #[test]
    fn changes_wait_for_the_previous_answer_and_take_its_revision() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let net = NetCommands(tx);
        let now = Instant::now();
        let mut session = VaultSession {
            open: true,
            state: Some(state(6)),
            ..Default::default()
        };
        let rights = |rank, tab, copper| Change::Rights {
            rank,
            tab,
            rights: TabRights {
                state: 3,
                items_per_day: 10,
                copper_per_day: copper,
            },
        };
        session.enqueue(rights(1, 0, 0), &net, now);
        session.enqueue(rights(1, 6, 10_000), &net, now);
        let first = sent(&rx);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, 7);
        assert_eq!(first[0].1[4], 6, "stamped with revision 6");
        // The same revision again (another member's view, say) does not release the queue.
        session.on_state(state(6), &net, now);
        assert!(sent(&rx).is_empty());
        session.on_state(state(7), &net, now);
        assert!(
            sent(&rx).is_empty(),
            "the next change waits for the pacing gap"
        );
        session.pump(&net, now + Duration::from_millis(150));
        assert!(sent(&rx).is_empty());
        session.pump(&net, now + PACING);
        let second = sent(&rx);
        assert_eq!(second.len(), 1);
        assert_eq!((second[0].1[4], second[0].1[13]), (7, 6));
        session.on_state(state(8), &net, now);
        assert!(sent(&rx).is_empty());
        assert!(session.awaiting.is_none());
    }

    fn opened(
        revision: u64,
    ) -> (
        VaultSession,
        crossbeam_channel::Receiver<ClientCommand>,
        NetCommands,
    ) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let session = VaultSession {
            open: true,
            state: Some(state(revision)),
            ..Default::default()
        };
        (session, rx, NetCommands(tx))
    }

    fn withdraw(to: Option<Pos>) -> Change {
        Change::Withdraw {
            from: (0, 3),
            to,
            item_guid_low: 0x010f_88ee,
        }
    }

    /// A kind 4 refusal answers the change in flight at once: the queue goes on without the
    /// timeout, and the code is shown.
    #[test]
    fn a_refusal_ends_the_wait_and_says_why() {
        let (mut session, rx, net) = opened(0x1c);
        let now = Instant::now();
        session.enqueue(Change::DepositMoney(5), &net, now);
        session.enqueue(Change::WithdrawMoney(1), &net, now);
        assert_eq!(sent(&rx).len(), 1);
        session.on_error(0x0e, &net, now);
        session.pump(&net, now + PACING);
        assert_eq!(
            sent(&rx)[0].0,
            4,
            "the next change goes out without the timeout"
        );
        assert_eq!(
            session.notice.as_deref(),
            Some("The vault refused that (code 0x0e).")
        );
        session.on_error(0x07, &net, now);
        assert_eq!(
            session.notice.as_deref(),
            Some("That item is no longer in the vault.")
        );
        assert!(session.awaiting.is_none());
    }

    /// A refused bag slot falls back silently to anywhere and is remembered for the session; a
    /// refused fallback does not loop.
    #[test]
    fn a_refused_bag_slot_falls_back_once_to_anywhere() {
        let (mut session, rx, net) = opened(0x1c);
        let now = Instant::now();
        session.enqueue(withdraw(Some((0x14, 7))), &net, now);
        let first = sent(&rx);
        assert_eq!(first[0].1[12..18], [1, 0, 3, 0, 0x14, 7]);
        session.on_error(0x08, &net, now);
        session.pump(&net, now + PACING);
        let fallback = sent(&rx);
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].1[12..18], [1, 0, 3, 0, 0xff, 0xff]);
        assert_eq!(session.notice, None, "no message for this case");
        assert_eq!(session.bag_slot_withdrawals, Some(false));
        session.on_error(0x08, &net, now);
        session.pump(&net, now + PACING * 2);
        assert!(sent(&rx).is_empty());
        assert!(session.queue.is_empty());
    }

    /// An accepted withdrawal into a bag slot keeps the bag slot in use.
    #[test]
    fn an_accepted_bag_slot_is_kept() {
        let (mut session, rx, net) = opened(0x1c);
        let now = Instant::now();
        session.enqueue(withdraw(Some((0x14, 7))), &net, now);
        session.on_state(state(0x1d), &net, now);
        assert_eq!(session.bag_slot_withdrawals, Some(true));
        let _ = sent(&rx);
    }

    /// One user action, one request: a repeat of a change on its way is dropped, and a queued
    /// withdrawal of an item the latest state no longer holds is dropped.
    #[test]
    fn repeats_and_withdrawals_of_departed_items_are_not_sent() {
        let (mut session, rx, net) = opened(0x1c);
        let now = Instant::now();
        session.enqueue(withdraw(None), &net, now);
        session.enqueue(withdraw(None), &net, now);
        assert_eq!(sent(&rx).len(), 1);
        assert!(session.queue.is_empty());
        // Another queued withdrawal of the same item, by another route.
        session.queue.push_back(withdraw(Some((0x13, 1))));
        let mut gone = state(0x1d);
        gone.tabs[0].items.clear();
        session.on_state(gone, &net, now);
        assert!(sent(&rx).is_empty());
        assert!(session.queue.is_empty());
    }

    /// A refused rank setting is kept with its values and code until the same setting is
    /// accepted.
    #[test]
    fn a_refused_rank_setting_is_kept_until_accepted() {
        let (mut session, rx, net) = opened(0x18);
        let now = Instant::now();
        let rights = Change::Rights {
            rank: 1,
            tab: 0,
            rights: TabRights {
                state: 3,
                items_per_day: 0,
                copper_per_day: 0,
            },
        };
        session.enqueue(rights.clone(), &net, now);
        session.on_error(0x0d, &net, now);
        let snap = session.snapshot();
        assert_eq!(snap.refusals.len(), 1);
        assert_eq!(
            (
                snap.refusals[0].rank,
                snap.refusals[0].tab,
                snap.refusals[0].code
            ),
            (1, 0, 0x0d)
        );
        assert_eq!(snap.refusals[0].rights.state, 3);
        session.enqueue(rights, &net, now);
        session.pump(&net, now + PACING);
        session.on_state(state(0x19), &net, now + PACING);
        assert!(session.snapshot().refusals.is_empty());
        let _ = sent(&rx);
    }

    fn moved() -> Change {
        Change::VaultMove {
            from: (0, 3),
            to: (0, 9),
            via: (0x13, 0),
            item_guid_low: 0x010f_88ee,
        }
    }

    /// Vault slot to vault slot: the withdrawal into the bag slot first; the deposit from it only
    /// once the state shows the item gone from the vault.
    #[test]
    fn a_vault_move_withdraws_then_deposits_after_the_state_confirms() {
        let (mut session, rx, net) = opened(0x20);
        let now = Instant::now();
        session.enqueue(moved(), &net, now);
        let first = sent(&rx);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].1[12..18], [1, 0, 3, 0, 0x13, 0]);
        let mut gone = state(0x21);
        gone.tabs[0].items.clear();
        session.on_state(gone, &net, now);
        session.pump(&net, now + PACING);
        let second = sent(&rx);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].1[12..18], [0, 0x13, 0, 1, 0, 9]);
        assert_eq!(second[0].1[18..22], 0x010f_88ee_u32.to_le_bytes());
    }

    /// A vault move refused, unanswered, or answered with the item still in the vault never
    /// sends its deposit.
    #[test]
    fn a_vault_move_stops_when_its_first_step_fails() {
        let (mut session, rx, net) = opened(0x20);
        let now = Instant::now();
        session.enqueue(moved(), &net, now);
        session.on_error(0x0e, &net, now);
        session.pump(&net, now + PACING);
        assert_eq!(sent(&rx).len(), 1, "the withdrawal only");
        assert_eq!(
            session.notice.as_deref(),
            Some("The vault refused that (code 0x0e).")
        );
        // Answered, but the item is still there.
        session.enqueue(moved(), &net, now + PACING);
        session.on_state(state(0x21), &net, now + PACING);
        session.pump(&net, now + PACING * 2);
        assert_eq!(sent(&rx).len(), 1, "the second withdrawal only");
        assert!(session.queue.is_empty());
        assert!(session.notice.is_some());
        // Unanswered.
        session.enqueue(moved(), &net, now + PACING * 3);
        let _ = sent(&rx);
        session.check_timeout(&net, now + PACING * 3 + ANSWER_TIMEOUT + PACING);
        assert_eq!(
            session.notice.as_deref(),
            Some("The vault did not answer; the move stopped.")
        );
        assert!(sent(&rx).is_empty());
        assert!(session.queue.is_empty() && session.awaiting.is_none());
    }

    fn banked() -> Change {
        Change::BankDeposit {
            src: (-1, 3),
            via: (0, 1),
            via_pos: (0xff, 23),
            to: (0, 9),
            item_guid: 0x4000_0000_0123_4567,
        }
    }

    /// From the bank: the stock item move into the bag slot, then the deposit once the item
    /// shows there. A vault state meanwhile does not count as the answer.
    #[test]
    fn a_bank_deposit_moves_the_item_to_the_bags_first() {
        let (mut session, rx, net) = opened(0x20);
        let now = Instant::now();
        session.enqueue(banked(), &net, now);
        let commands: Vec<_> = rx.try_iter().collect();
        assert!(
            matches!(
                commands.as_slice(),
                [ClientCommand::SwapInvItem {
                    src_slot: 41,
                    dst_slot: 23
                }]
            ),
            "{commands:?}"
        );
        assert_eq!(session.bank_wait_slot(), Some((0, 1)));
        session.on_state(state(0x21), &net, now);
        session.on_bag_slot(None, &net, now);
        session.on_bag_slot(Some(0x99), &net, now);
        assert!(sent(&rx).is_empty());
        session.on_bag_slot(Some(0x4000_0000_0123_4567), &net, now);
        session.pump(&net, now + PACING);
        let deposit = sent(&rx);
        assert_eq!(deposit.len(), 1);
        assert_eq!(deposit[0].1[12..18], [0, 0xff, 23, 1, 0, 9]);
        assert_eq!(deposit[0].1[18..22], 0x0123_4567_u32.to_le_bytes());
    }

    /// A bank item that never reaches the bags is not deposited.
    #[test]
    fn a_bank_deposit_stops_when_the_item_does_not_arrive() {
        let (mut session, rx, net) = opened(0x20);
        let now = Instant::now();
        session.enqueue(banked(), &net, now);
        let _ = rx.try_iter().count();
        session.check_timeout(&net, now + ANSWER_TIMEOUT + PACING);
        assert_eq!(
            session.notice.as_deref(),
            Some("The item did not reach your bags.")
        );
        session.on_bag_slot(Some(0x4000_0000_0123_4567), &net, now + ANSWER_TIMEOUT * 2);
        session.pump(&net, now + ANSWER_TIMEOUT * 3);
        assert!(sent(&rx).is_empty());
    }
}
