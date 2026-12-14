//! The `KeldurnVault` addon over the player's own stock FrameXML: the STATIC small money frame,
//! the stock money input, the held vault item placed into a bag slot (stock bag buttons and a
//! Bagshui-style empty-slot stack), and the options and log views.

use benilla_ui::script::keldurn_vault::{
    LogLineView, LogView, RankView, RefusalView, RightsView, VaultIntent, VaultItemView,
    VaultSnapshot, VaultTabView,
};
use benilla_ui::script::{ScriptCall, UiScript};

use super::test_ui::load_ui;

const ADDON: &str = include_str!("../../../keldurn-plus/addons/KeldurnVault/KeldurnVault.lua");

fn vm() -> Option<UiScript> {
    benilla_formats::wow_data_or_skip!(None);
    let mut s = UiScript::new().unwrap();
    s.keep_calls();
    for f in [
        "Interface\\FrameXML\\GlobalStrings.lua",
        "Interface\\FrameXML\\Fonts.xml",
        "Interface\\FrameXML\\BasicControls.xml",
        "Interface\\FrameXML\\LocaleProperties.lua",
        r"Interface\FrameXML\UIParent.xml",
        r"Interface\FrameXML\MoneyFrame.lua",
        r"Interface\FrameXML\MoneyFrame.xml",
        r"Interface\FrameXML\MoneyInputFrame.lua",
        r"Interface\FrameXML\MoneyInputFrame.xml",
        "Interface\\FrameXML\\GameTooltip.xml",
        r"Interface\FrameXML\UIPanelTemplates.lua",
        r"Interface\FrameXML\UIPanelTemplates.xml",
        "Interface\\FrameXML\\StaticPopup.xml",
        "Interface\\FrameXML\\StackSplitFrame.xml",
        "Interface\\FrameXML\\ContainerFrame.xml",
    ] {
        load_ui(&s, f);
    }
    // The bag verbs the addon wraps, as test doubles for the engine's.
    s.run(
        r#"
        SlashCmdList = SlashCmdList or {}
        cursorItem = false
        bagItems = {}
        function GetItemInfo(id) if id == 12210 then return "Roast Raptor", "item:12210", 1, 1, "", "", 20, "", "Interface\\Icons\\Food" end end
        function CursorHasItem() return cursorItem end
        function ClearCursor() cursorItem = false end
        function PickupContainerItem(bag, slot) cursorItem = true; picked = bag .. ":" .. slot end
        function UseContainerItem(bag, slot) usedItem = bag .. ":" .. slot end
        function GetContainerItemInfo(bag, slot) return bagItems[bag .. ":" .. slot] end
        bagSizes = {[0] = 2}
        function GetContainerNumSlots(bag) return bagSizes[bag] or 0 end
        function GetInventoryItemLink() return nil end
        "#,
    )
    .unwrap();
    s.run(ADDON).unwrap();
    assert!(s.errors().is_empty(), "{:?}", s.errors());
    Some(s)
}

fn open(generation: u64, money: u32) -> VaultSnapshot {
    VaultSnapshot {
        generation,
        open: true,
        money,
        tabs: vec![VaultTabView {
            name: "Main".into(),
            icon: 0,
            items: vec![VaultItemView {
                slot: 0,
                entry: 12210,
                count: 5,
            }],
        }],
        tab_price: 100_000,
        ..Default::default()
    }
}

fn ranks() -> Vec<RankView> {
    (0..5)
        .map(|rank| RankView {
            rank,
            tabs: [RightsView {
                state: if rank == 0 { 0 } else { 3 },
                items_per_day: if rank <= 2 { 10 } else { 0 },
                copper_per_day: 0,
            }; 6],
            money: RightsView::default(),
        })
        .collect()
}

fn vault_calls(s: &mut UiScript) -> Vec<VaultIntent> {
    s.take_script_calls()
        .into_iter()
        .filter_map(|call| match call {
            ScriptCall::KeldurnVault(intent) => Some(intent),
            _ => None,
        })
        .collect()
}

fn opened() -> Option<UiScript> {
    let mut s = vm()?;
    s.set_vault_snapshot(open(1, 0));
    s.tick(0.1);
    Some(s)
}

#[test]
fn the_vault_money_is_a_static_stock_money_frame() {
    let Some(mut s) = vm() else { return };
    s.set_vault_snapshot(open(1, 1_234_567));
    s.tick(0.1);
    assert!(s
        .eval::<bool>("return KeldurnVaultFrame:IsShown()")
        .unwrap());
    assert_eq!(
        s.eval::<String>(
            "return KeldurnVaultMoney.moneyType..' '..KeldurnVaultMoneyGoldButton:GetText()..'/'..\
             KeldurnVaultMoneySilverButton:GetText()..'/'..KeldurnVaultMoneyCopperButton:GetText()"
        )
        .unwrap(),
        "STATIC 123/45/67"
    );
    // PLAYER_MONEY moves only a PLAYER-typed frame.
    s.fire_event("PLAYER_MONEY", vec![]);
    assert_eq!(
        s.eval::<String>("return KeldurnVaultMoneyGoldButton:GetText()")
            .unwrap(),
        "123"
    );
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

#[test]
fn the_stock_money_input_sends_its_copper() {
    let Some(mut s) = opened() else { return };
    s.run(
        "KeldurnVaultFrame.depositMoney:Click(); \
         KeldurnVaultMoneyInputGold:SetText('1'); KeldurnVaultMoneyInputSilver:SetText('2'); \
         KeldurnVaultMoneyInputCopper:SetText('3')",
    )
    .unwrap();
    assert!(s
        .eval::<bool>("return KeldurnVaultMoneyDialog:IsShown()")
        .unwrap());
    s.run("for _, k in ipairs({KeldurnVaultMoneyDialog:GetChildren()}) do if k.GetText and k:GetText() == 'OK' then k:Click() end end").unwrap();
    // Reopened, the stock reset leaves the boxes empty.
    s.run("KeldurnVaultFrame.withdrawMoney:Click()").unwrap();
    assert_eq!(
        s.eval::<String>("return KeldurnVaultMoneyInputGold:GetText()")
            .unwrap(),
        ""
    );
    assert_eq!(vault_calls(&mut s), vec![VaultIntent::DepositMoney(10203)]);
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

#[test]
fn a_held_vault_item_replaces_the_cursor_and_lands_in_the_clicked_empty_bag_slot() {
    let Some(mut s) = opened() else { return };
    // Lift slot 0: the cursor takes the item's icon, and the cursor reads as holding an item.
    s.run("KeldurnVaultFrame.slots[0]:Click('LeftButton')")
        .unwrap();
    assert_eq!(
        s.vault_held_icon().as_deref(),
        Some("Interface\\Icons\\Food")
    );
    assert!(s.eval::<bool>("return CursorHasItem() == 1").unwrap());
    // An occupied bag slot keeps the hold.
    s.run("bagItems['1:4'] = 'tex'; PickupContainerItem(1, 4)")
        .unwrap();
    assert!(s
        .eval::<bool>("return KeldurnVaultHeld:IsShown() and picked == nil")
        .unwrap());
    // A stock bag button (pfUI's bags use the same template): bag 2, empty slot 7.
    s.run(
        "local bag = CreateFrame('Frame', 'TestBag', UIParent); bag:SetID(2); \
         local b = CreateFrame('Button', 'TestBagItem7', bag, 'ContainerFrameItemButtonTemplate'); \
         b:SetID(7); this = b; ContainerFrameItemButton_OnClick('LeftButton')",
    )
    .unwrap();
    assert!(!s.eval::<bool>("return KeldurnVaultHeld:IsShown()").unwrap());
    assert_eq!(s.vault_held_icon(), None);
    assert!(s
        .eval::<bool>("return picked == nil and not CursorHasItem()")
        .unwrap());
    // Bagshui's empty-slot stack: a click with an empty cursor only toggles the stack; with
    // something held it picks the first empty slot and calls PickupContainerItem.
    s.run(
        "function BagshuiStackClick() \
           if not CursorHasItem() then stackToggled = true; return end \
           PickupContainerItem(3, 5) \
         end",
    )
    .unwrap();
    s.run("KeldurnVaultFrame.slots[0]:Click('LeftButton'); BagshuiStackClick()")
        .unwrap();
    assert!(s
        .eval::<bool>("return stackToggled == nil and not KeldurnVaultHeld:IsShown()")
        .unwrap());
    // Esc's CloseMenus drops a hold; a right click on a bag item drops it without using it; a
    // bag addon's ClearCursor drops it.
    s.run("KeldurnVaultFrame.slots[0]:Click('LeftButton')")
        .unwrap();
    assert!(s.eval::<bool>("return CloseMenus() == 1").unwrap());
    assert!(!s.eval::<bool>("return KeldurnVaultHeld:IsShown()").unwrap());
    s.run("KeldurnVaultFrame.slots[0]:Click('LeftButton'); UseContainerItem(3, 1)")
        .unwrap();
    assert!(s
        .eval::<bool>("return usedItem == nil and not KeldurnVaultHeld:IsShown()")
        .unwrap());
    s.run("KeldurnVaultFrame.slots[0]:Click('LeftButton'); ClearCursor()")
        .unwrap();
    assert!(!s.eval::<bool>("return KeldurnVaultHeld:IsShown()").unwrap());
    assert_eq!(s.vault_held_icon(), None);
    // With nothing held the bag hooks are the stock ones again.
    s.run("PickupContainerItem(1, 2)").unwrap();
    assert!(s.eval::<bool>("return picked == '1:2'").unwrap());
    assert_eq!(
        vault_calls(&mut s),
        vec![
            VaultIntent::Withdraw {
                tab: 0,
                vault_slot: 0,
                bag_slot: Some((2, 7)),
            },
            VaultIntent::Withdraw {
                tab: 0,
                vault_slot: 0,
                bag_slot: Some((3, 5)),
            },
        ]
    );
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

#[test]
fn deposits_withdrawals_and_close_still_send() {
    let Some(mut s) = opened() else { return };
    s.run("UseContainerItem(2, 8)").unwrap();
    s.run("PickupContainerItem(1, 3); KeldurnVaultFrame.slots[5]:Click('LeftButton')")
        .unwrap();
    s.run("KeldurnVaultFrame.slots[0]:Click('RightButton')")
        .unwrap();
    s.run("KeldurnVaultFrame:Hide()").unwrap();
    assert_eq!(
        vault_calls(&mut s),
        vec![
            VaultIntent::Deposit {
                bag: 2,
                slot: 8,
                tab: 0,
                vault_slot: 1,
                via: None
            },
            VaultIntent::Deposit {
                bag: 1,
                slot: 3,
                tab: 0,
                vault_slot: 5,
                via: None
            },
            VaultIntent::Withdraw {
                tab: 0,
                vault_slot: 0,
                bag_slot: None
            },
            VaultIntent::Close,
        ]
    );
    // A server close hides without echoing a close.
    s.set_vault_snapshot(open(2, 0));
    s.tick(0.1);
    let _ = vault_calls(&mut s);
    s.set_vault_snapshot(VaultSnapshot {
        generation: 3,
        ..Default::default()
    });
    s.tick(0.1);
    assert!(!s
        .eval::<bool>("return KeldurnVaultFrame:IsShown()")
        .unwrap());
    assert!(vault_calls(&mut s).is_empty());
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

/// Options asks for the rank rights, shows them once they arrive, keeps edits local, and Save
/// sends only what changed before going back to the slots.
#[test]
fn options_edit_locally_and_save_sends_only_the_changes() {
    let Some(mut s) = opened() else { return };
    s.run("KeldurnVaultFrame.options:Click()").unwrap();
    assert!(s
        .eval::<bool>(
            "return KeldurnVaultFrame.optionsView:IsShown() and not KeldurnVaultFrame.slotView:IsShown()"
        )
        .unwrap());
    assert_eq!(vault_calls(&mut s), vec![VaultIntent::RequestSettings]);
    // The rights arrive.
    let mut snap = open(2, 0);
    snap.ranks = Some(ranks());
    s.set_vault_snapshot(snap);
    s.tick(0.1);
    let row = |s: &UiScript, rank: u8| {
        s.eval::<String>(&format!(
            "local r = KeldurnVaultFrame.rankRows[{rank}]; \
             return r.name:GetText()..'|'..r.state:GetText()..'|'..r.items:GetText()..'|'..r.gold:GetText()"
        ))
        .unwrap()
    };
    assert_eq!(row(&s, 1), "Officer|Deposit|10|0");
    assert_eq!(row(&s, 4), "Initiate|Deposit|0|0");
    assert_eq!(
        s.eval::<String>("return KeldurnVaultFrame.buyTab:GetText()")
            .unwrap(),
        "Buy tab 10g"
    );
    // Edits: icon cycled twice, name, rank 1 access cycled to Hidden, rank 2 items, rank 3 gold.
    s.run(
        "KeldurnVaultFrame.iconButton:Click('RightButton'); KeldurnVaultFrame.iconButton:Click('LeftButton'); \
         KeldurnVaultFrame.nameBox:SetText('Mats'); \
         KeldurnVaultFrame.rankRows[1].state:Click(); \
         KeldurnVaultFrame.rankRows[2].items:SetText('25'); \
         KeldurnVaultFrame.rankRows[3].gold:SetText('5')",
    )
    .unwrap();
    assert_eq!(row(&s, 1), "Officer|Hidden|10|0");
    // Nothing is sent before Save; a fresh snapshot does not clobber the edits.
    let mut snap = open(3, 0);
    snap.ranks = Some(ranks());
    s.set_vault_snapshot(snap);
    s.tick(0.1);
    assert_eq!(row(&s, 2), "Veteran|Deposit|25|0");
    assert!(vault_calls(&mut s).is_empty());
    s.run("KeldurnVaultFrame.save:Click()").unwrap();
    assert!(s
        .eval::<bool>("return KeldurnVaultFrame.slotView:IsShown()")
        .unwrap());
    assert_eq!(
        vault_calls(&mut s),
        vec![
            VaultIntent::RenameTab {
                tab: 0,
                icon: 2,
                name: "Mats".into()
            },
            VaultIntent::SetRights {
                rank: 1,
                tab: 0,
                state: 0,
                items_per_day: 10,
                copper_per_day: 0
            },
            VaultIntent::SetRights {
                rank: 2,
                tab: 0,
                state: 3,
                items_per_day: 25,
                copper_per_day: 0
            },
            VaultIntent::SetRights {
                rank: 3,
                tab: 6,
                state: 0,
                items_per_day: 0,
                copper_per_day: 50_000
            },
        ]
    );
    // Cancel discards.
    s.run(
        "KeldurnVaultFrame.options:Click(); KeldurnVaultFrame.nameBox:SetText('Junk'); \
         KeldurnVaultFrame.cancelOptions:Click()",
    )
    .unwrap();
    assert_eq!(vault_calls(&mut s), vec![VaultIntent::RequestSettings]);
    assert!(s
        .eval::<bool>("return KeldurnVaultFrame.slotView:IsShown()")
        .unwrap());
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

/// Buying a tab spends the guild's money: it goes through the stock confirmation popup.
#[test]
fn buy_tab_asks_through_a_stock_popup_first() {
    let Some(mut s) = opened() else { return };
    s.run("KeldurnVaultFrame.options:Click(); KeldurnVaultFrame.buyTab:Click()")
        .unwrap();
    let _ = vault_calls(&mut s);
    assert!(s
        .eval::<bool>(
            "return StaticPopup1:IsShown() and StaticPopup1.which == 'KELDURN_VAULT_BUY_TAB' \
             and string.find(StaticPopup1Text:GetText(), '10g') ~= nil"
        )
        .unwrap());
    s.run("StaticPopup1Button2:Click()").unwrap();
    assert!(vault_calls(&mut s).is_empty());
    s.run("KeldurnVaultFrame.buyTab:Click(); StaticPopup1Button1:Click()")
        .unwrap();
    assert_eq!(vault_calls(&mut s), vec![VaultIntent::BuyTab]);
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

#[test]
fn the_logs_ask_for_their_tab_and_list_the_lines() {
    let Some(mut s) = opened() else { return };
    s.run("KeldurnVaultFrame.options:Click(); KeldurnVaultFrame.goldLog:Click()")
        .unwrap();
    assert_eq!(
        vault_calls(&mut s),
        vec![VaultIntent::RequestSettings, VaultIntent::RequestLog(6)]
    );
    assert!(s
        .eval::<bool>("return KeldurnVaultFrame.logView:IsShown()")
        .unwrap());
    let mut snap = open(2, 0);
    snap.log = Some(LogView {
        tab: 6,
        lines: vec![
            LogLineView {
                time: 1_797_188_517,
                player: "Playerone".into(),
                kind: 3,
                copper: 1,
                ..Default::default()
            },
            LogLineView {
                time: 1_797_188_190,
                player: "Playerone".into(),
                kind: 5,
                raw: "ff ff 00 ff".into(),
                ..Default::default()
            },
        ],
    });
    s.set_vault_snapshot(snap);
    s.tick(0.1);
    let line = |s: &UiScript, i: u8| {
        s.eval::<String>(&format!("return KeldurnVaultFrame.logLines[{i}]:GetText()"))
            .unwrap()
    };
    assert!(
        line(&s, 1).ends_with("Playerone   deposited 1c"),
        "{}",
        line(&s, 1)
    );
    assert!(
        line(&s, 2).ends_with("event 5: ff ff 00 ff"),
        "{}",
        line(&s, 2)
    );
    s.run("KeldurnVaultFrame.back:Click()").unwrap();
    assert!(s
        .eval::<bool>("return KeldurnVaultFrame.optionsView:IsShown()")
        .unwrap());
    // The items log of the current tab.
    s.run("KeldurnVaultFrame.itemsLog:Click()").unwrap();
    assert_eq!(vault_calls(&mut s), vec![VaultIntent::RequestLog(0)]);
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

/// A rank setting the server refused shows on its row with the code and the values asked for;
/// Save sends it again, and the other rows stay as the server has them.
#[test]
fn a_refused_rank_setting_shows_on_its_row_and_save_resends_it() {
    let Some(mut s) = opened() else { return };
    let mut snap = open(2, 0);
    snap.ranks = Some(ranks());
    snap.refusals = vec![RefusalView {
        rank: 1,
        tab: 0,
        rights: RightsView {
            state: 3,
            items_per_day: 0,
            copper_per_day: 0,
        },
        code: 0x0d,
    }];
    s.set_vault_snapshot(snap);
    s.tick(0.1);
    s.run("KeldurnVaultFrame.options:Click()").unwrap();
    let row = |s: &UiScript, rank: u8| {
        s.eval::<String>(&format!(
            "local r = KeldurnVaultFrame.rankRows[{rank}]; \
             return r.state:GetText()..'|'..r.items:GetText()..'|'..(r.error:GetText() or '')"
        ))
        .unwrap()
    };
    assert_eq!(row(&s, 1), "Deposit|0|Refused (code 0x0d)");
    assert_eq!(row(&s, 2), "Deposit|10|");
    let _ = vault_calls(&mut s);
    s.run("KeldurnVaultFrame.save:Click()").unwrap();
    assert_eq!(
        vault_calls(&mut s),
        vec![VaultIntent::SetRights {
            rank: 1,
            tab: 0,
            state: 3,
            items_per_day: 0,
            copper_per_day: 0
        }]
    );
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

fn notice(s: &UiScript) -> String {
    s.eval::<String>("return KeldurnVaultFrame.notice:GetText() or ''")
        .unwrap()
}

/// A held vault item put down on another vault slot moves there through a free bag slot; the
/// same slot cancels, an occupied one refuses, and without a free bag slot nothing is sent.
#[test]
fn a_held_vault_item_moves_to_another_vault_slot_through_a_free_bag_slot() {
    let Some(mut s) = vm() else { return };
    let mut snap = open(1, 0);
    snap.tabs[0].items.push(VaultItemView {
        slot: 1,
        entry: 12210,
        count: 2,
    });
    s.set_vault_snapshot(snap);
    s.tick(0.1);
    s.run("KeldurnVaultFrame.slots[0]:Click('LeftButton'); KeldurnVaultFrame.slots[1]:Click('LeftButton')")
        .unwrap();
    assert_eq!(notice(&s), "That vault slot is taken.");
    assert!(s.eval::<bool>("return KeldurnVaultHeld:IsShown()").unwrap());
    s.run("KeldurnVaultFrame.slots[0]:Click('LeftButton')")
        .unwrap();
    assert!(!s.eval::<bool>("return KeldurnVaultHeld:IsShown()").unwrap());
    assert!(vault_calls(&mut s).is_empty());
    s.run("bagItems['0:1'] = 'x'; KeldurnVaultFrame.slots[0]:Click('LeftButton'); KeldurnVaultFrame.slots[7]:Click('LeftButton')")
        .unwrap();
    assert!(!s.eval::<bool>("return KeldurnVaultHeld:IsShown()").unwrap());
    assert_eq!(
        vault_calls(&mut s),
        vec![VaultIntent::Move {
            from: (0, 0),
            to: (0, 7),
            via: (0, 2)
        }]
    );
    // No free bag slot.
    s.run("bagItems['0:2'] = 'x'; KeldurnVaultFrame.slots[0]:Click('LeftButton'); KeldurnVaultFrame.slots[7]:Click('LeftButton')")
        .unwrap();
    assert_eq!(notice(&s), "You need a free bag slot for that.");
    assert!(vault_calls(&mut s).is_empty());
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}

/// An item from the player's bank dropped on a vault slot names a free bag slot to pass
/// through; without one nothing is sent.
#[test]
fn a_bank_item_deposits_through_a_free_bag_slot() {
    let Some(mut s) = opened() else { return };
    s.run("PickupContainerItem(-1, 3); KeldurnVaultFrame.slots[5]:Click('LeftButton')")
        .unwrap();
    assert_eq!(
        vault_calls(&mut s),
        vec![VaultIntent::Deposit {
            bag: -1,
            slot: 3,
            tab: 0,
            vault_slot: 5,
            via: Some((0, 1))
        }]
    );
    s.run("bagItems['0:1'] = 'x'; bagItems['0:2'] = 'x'; PickupContainerItem(6, 2); KeldurnVaultFrame.slots[5]:Click('LeftButton')")
        .unwrap();
    assert_eq!(notice(&s), "You need a free bag slot for that.");
    assert!(vault_calls(&mut s).is_empty());
    assert!(s.errors().is_empty(), "{:?}", s.errors());
}
