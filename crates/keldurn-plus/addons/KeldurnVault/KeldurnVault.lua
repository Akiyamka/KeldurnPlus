-- Original guild vault window. Every change is a request to the server; the window only shows
-- the state the server sends back (KeldurnVaultSnapshot) and hands typed requests to the client
-- (KeldurnVaultAction). Three views share the tab row: the slots, a tab's options, and a log.

local COLS, ROWS = 14, 7            -- 98 slots until the server shows more
local SLOT, GAP, PAD = 34, 4, 18
local TAB_HEIGHT, TAB_WIDTH = 26, 120
local QUESTION = "Interface\\Icons\\INV_Misc_QuestionMark"
-- The tab icons, by the index the server keeps for a tab (the rename's second byte; the state
-- echoes it after the tab name).
local ICONS = {
    [0] = "Interface\\Icons\\INV_Sword_04",
    [1] = "Interface\\Icons\\INV_Misc_Bandage_15",
    [2] = "Interface\\Icons\\INV_Potion_51",
    [3] = "Interface\\Icons\\INV_Fabric_Silk_01",
    [4] = "Interface\\Icons\\INV_Misc_Gem_Opal_01",   -- Citrine's icon
}
local ICON_COUNT = 5
local RANK_NAMES = {"Officer", "Veteran", "Member", "Initiate"}
-- Tab access as rank rights: bit 1 view, bit 2 deposit (3 was the server's default).
local STATE_NAMES = {[0] = "Hidden", [1] = "Visible", [3] = "Deposit"}
local STATE_NEXT = {[0] = 1, [1] = 3, [3] = 0}
local MONEY_TAB = 6

local snapshot, generation = nil, nil
local selectedTab = 1
local mode = "slots"                -- "slots", "options" or "log"
local closingFromServer = false
local lastPickup = nil              -- {bag, slot} of the last bag item put on the cursor
local held = nil                    -- a lifted vault item: {tab = 0-based, slot = 0-based, entry = id}
local slots, tabButtons = {}, {}
local rows = ROWS

local frame = CreateFrame("Frame", "KeldurnVaultFrame", UIParent)
frame:SetFrameStrata("DIALOG"); frame:EnableMouse(true); frame:SetMovable(true)
frame:SetPoint("CENTER", UIParent, "CENTER", 0, 40)
frame:RegisterForDrag("LeftButton")
frame:SetScript("OnDragStart", function() this:StartMoving() end)
frame:SetScript("OnDragStop", function() this:StopMovingOrSizing() end)
frame:SetBackdrop({bgFile="Interface\\DialogFrame\\UI-DialogBox-Background",
    edgeFile="Interface\\DialogFrame\\UI-DialogBox-Border", tile=true, tileSize=32,
    edgeSize=32, insets={left=11,right=12,top=12,bottom=11}})
frame:Hide()
table.insert(UISpecialFrames, "KeldurnVaultFrame")

local function label(parent, template)
    local text = parent:CreateFontString(nil, "OVERLAY", template or "GameFontHighlight")
    text:SetJustifyH("LEFT")
    return text
end
local function button(parent, text, width, click)
    local b = CreateFrame("Button", nil, parent, "UIPanelButtonTemplate")
    b:SetWidth(width); b:SetHeight(22); b:SetText(text); b:SetScript("OnClick", click)
    return b
end
local function view()
    local v = CreateFrame("Frame", nil, frame)
    v:SetAllPoints(frame)
    return v
end
local function dialog(name, width, height)
    local d = CreateFrame("Frame", name, frame)
    d:SetWidth(width); d:SetHeight(height)
    d:SetPoint("CENTER", frame, "CENTER", 0, 0)
    d:SetFrameStrata("FULLSCREEN_DIALOG"); d:EnableMouse(true)
    d:SetBackdrop({bgFile="Interface\\DialogFrame\\UI-DialogBox-Background",
        edgeFile="Interface\\DialogFrame\\UI-DialogBox-Border", tile=true, tileSize=32,
        edgeSize=32, insets={left=11,right=12,top=12,bottom=11}})
    d:Hide()
    return d
end
local function input(parent, width, numeric, letters)
    local e = CreateFrame("EditBox", nil, parent)
    e:SetWidth(width); e:SetHeight(22)
    e:SetFontObject(GameFontHighlight)
    e:SetAutoFocus(false); e:SetMaxLetters(letters)
    if numeric then e:SetNumeric(true) end
    e:SetTextInsets(6, 6, 0, 0)
    e:SetBackdrop({bgFile="Interface\\ChatFrame\\ChatFrameBackground",
        edgeFile="Interface\\Tooltips\\UI-Tooltip-Border", tile=true, tileSize=16, edgeSize=12,
        insets={left=3,right=3,top=3,bottom=3}})
    e:SetBackdropColor(0, 0, 0, 0.8)
    e:SetScript("OnEscapePressed", function() this:ClearFocus() end)
    e:SetScript("OnEnterPressed", function() this:ClearFocus() end)
    return e
end
local function request(verb, a, b, c, d, e, f)
    if not KeldurnVaultAction then return false end
    return KeldurnVaultAction(verb, a, b, c, d, e, f)
end
local function moneyText(copper)
    local g = math.floor(copper / 10000)
    local s = math.floor(math.mod(copper, 10000) / 100)
    local c = math.mod(copper, 100)
    local parts = {}
    if g > 0 then table.insert(parts, g .. "g") end
    if s > 0 then table.insert(parts, s .. "s") end
    if c > 0 or table.getn(parts) == 0 then table.insert(parts, c .. "c") end
    return table.concat(parts, " ")
end
local function tabIcon(index)
    return ICONS[index or 0] or QUESTION
end

local title = label(frame, "GameFontNormal")
title:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + 4, -16)
title:SetText("Guild Vault")
local close = button(frame, "X", 28, function() frame:Hide() end)
close:SetPoint("TOPRIGHT", frame, "TOPRIGHT", -14, -12)
local notice = label(frame, "GameFontRed")
notice:SetPoint("TOPLEFT", title, "TOPRIGHT", 16, 0)

-- Tabs: icon and name, one button per tab the server lists.
local function tabButton(i)
    local b = tabButtons[i]
    if b then return b end
    b = CreateFrame("Button", nil, frame)
    b:SetWidth(TAB_WIDTH); b:SetHeight(TAB_HEIGHT)
    b:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + (i - 1) * (TAB_WIDTH + 4), -38)
    b:SetBackdrop({bgFile="Interface\\ChatFrame\\ChatFrameBackground",
        edgeFile="Interface\\Tooltips\\UI-Tooltip-Border", tile=true, tileSize=16, edgeSize=12,
        insets={left=3,right=3,top=3,bottom=3}})
    b.icon = b:CreateTexture(nil, "ARTWORK")
    b.icon:SetWidth(TAB_HEIGHT - 8); b.icon:SetHeight(TAB_HEIGHT - 8)
    b.icon:SetPoint("LEFT", b, "LEFT", 5, 0)
    b.text = label(b, "GameFontHighlightSmall")
    b.text:SetPoint("LEFT", b.icon, "RIGHT", 4, 0)
    b.text:SetWidth(TAB_WIDTH - TAB_HEIGHT - 6); b.text:SetHeight(TAB_HEIGHT)
    b:SetScript("OnClick", function()
        selectedTab = this.index
        if mode == "log" then mode = "options" end
        KeldurnVaultFrame_Render()
    end)
    b.index = i
    tabButtons[i] = b
    return b
end

local function gridTop() return -38 - TAB_HEIGHT - 8 end

local function itemTexture(entry)
    local _, _, _, _, _, _, _, _, texture = GetItemInfo(entry)
    return texture
end
local function itemName(entry)
    local name = GetItemInfo(entry)
    return name or ("item " .. entry)
end

local function currentTab()
    return snapshot and snapshot.tabs and snapshot.tabs[selectedTab]
end

local function freeSlot(tab)
    if not tab then return nil end
    for i = 0, rows * COLS - 1 do
        if not tab.items[i] then return i end
    end
    return nil
end

local NEED_BAG_SLOT = "You need a free bag slot for that."

-- A bag that takes any item: the backpack, or a bag whose item is a plain container (not a
-- quiver, ammo pouch or soul bag). An item the client has not cached yet counts as plain.
local function plainBag(bag)
    if bag == 0 then return true end
    local link = GetInventoryItemLink("player", ContainerIDToInventoryID(bag))
    local _, _, id = string.find(link or "", "item:(%d+)")
    if not id then return false end
    local _, _, _, _, itemType, subType = GetItemInfo(tonumber(id))
    return not itemType or (itemType ~= "Quiver" and subType ~= "Soul Bag" and subType ~= "Ammo Pouch")
end
-- The first empty slot in the bags the player carries, the only place the server deposits from
-- and the stop between two vault slots or between the bank and the vault.
local function freeBagSlot()
    for bag = 0, 4 do
        local size = GetContainerNumSlots(bag) or 0
        if size > 0 and plainBag(bag) then
            for slot = 1, size do
                if not GetContainerItemInfo(bag, slot) then return bag, slot end
            end
        end
    end
end

local function deposit(bag, slot, vaultSlot)
    local tab = currentTab()
    if not tab then return end
    vaultSlot = vaultSlot or freeSlot(tab)
    if not vaultSlot then
        notice:SetText("This tab is full.")
        return
    end
    -- From the player's bank (-1, bank bags 5..10): through a free bag slot first.
    if bag == -1 or bag >= 5 then
        local viaBag, viaSlot = freeBagSlot()
        if not viaBag then
            notice:SetText(NEED_BAG_SLOT)
            return
        end
        request("deposit", bag, slot, selectedTab - 1, vaultSlot, viaBag, viaSlot)
        return
    end
    request("deposit", bag, slot, selectedTab - 1, vaultSlot)
end

-- A held vault item put down on another vault slot: through a free bag slot (the client
-- withdraws into it, then deposits from it once the server confirms).
local function moveHeldTo(vaultSlot)
    local viaBag, viaSlot = freeBagSlot()
    if not viaBag then
        notice:SetText(NEED_BAG_SLOT)
        return
    end
    request("move", held.tab, held.slot, selectedTab - 1, vaultSlot, viaBag, viaSlot)
end

-- ===== Slot view =====
local slotView = view()

-- A vault item lifted off its slot, held until a bag slot click places it, as the stock bank's
-- items go into the bags. The engine's cursor shows its icon in place of the pointer, as for any
-- held item ("hold"). While held, CursorHasItem() answers 1 so bag addons treat a bag slot click
-- as a put-down (Bagshui's empty-slot stack does nothing on a click with an empty cursor) and
-- the click reaches PickupContainerItem, hooked below. Esc (the frame sits in UIMenus, which the
-- stock Escape closes before any window), a right click, a click on a vault slot or closing the
-- vault drops the hold.
local heldMarker = CreateFrame("Frame", "KeldurnVaultHeld", UIParent)
heldMarker:SetWidth(1); heldMarker:SetHeight(1)
heldMarker:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 0, 0)
heldMarker:Hide()
table.insert(UIMenus, "KeldurnVaultHeld")

local function cancelHeld()
    if heldMarker:IsShown() then heldMarker:Hide() end
    held = nil
end
heldMarker:SetScript("OnHide", function()
    held = nil
    request("hold")
    for _, b in pairs(slots) do b.icon:SetAlpha(1) end
end)

local function pickUp(b)
    held = {tab = selectedTab - 1, slot = b.slot, entry = b.entry}
    request("hold", itemTexture(b.entry) or QUESTION)
    b.icon:SetAlpha(0.4)
    heldMarker:Show()
end

local function slotButton(i)
    local b = slots[i]
    if b then return b end
    b = CreateFrame("Button", nil, slotView)
    b:SetWidth(SLOT); b:SetHeight(SLOT)
    local col, row = math.mod(i, COLS), math.floor(i / COLS)
    b:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + col * (SLOT + GAP), gridTop() - row * (SLOT + GAP))
    b.bg = b:CreateTexture(nil, "BACKGROUND")
    b.bg:SetTexture("Interface\\PaperDoll\\UI-Backpack-EmptySlot")
    b.bg:SetAllPoints(b)
    b.icon = b:CreateTexture(nil, "ARTWORK")
    b.icon:SetAllPoints(b)
    b.count = b:CreateFontString(nil, "OVERLAY", "NumberFontNormal")
    b.count:SetPoint("BOTTOMRIGHT", b, "BOTTOMRIGHT", -2, 2)
    b:SetHighlightTexture("Interface\\Buttons\\ButtonHilight-Square")
    b:RegisterForClicks("LeftButtonUp", "RightButtonUp")
    b:RegisterForDrag("LeftButton")
    b.slot = i
    b:SetScript("OnClick", function()
        if held then
            if held.tab == selectedTab - 1 and held.slot == this.slot then
                cancelHeld()
            elseif this.entry then
                notice:SetText("That vault slot is taken.")
            else
                moveHeldTo(this.slot)
                cancelHeld()
            end
        elseif CursorHasItem() and lastPickup then
            local bag, slot = lastPickup[1], lastPickup[2]
            ClearCursor()
            deposit(bag, slot, this.slot)
        elseif arg1 == "RightButton" and this.entry then
            request("withdraw", selectedTab - 1, this.slot)
        elseif arg1 == "LeftButton" and this.entry then
            pickUp(this)
        end
    end)
    b:SetScript("OnDragStart", function()
        if not held and not CursorHasItem() and this.entry then pickUp(this) end
    end)
    b:SetScript("OnReceiveDrag", function()
        if not held and CursorHasItem() and lastPickup then
            local bag, slot = lastPickup[1], lastPickup[2]
            ClearCursor()
            deposit(bag, slot, this.slot)
        end
    end)
    b:SetScript("OnEnter", function()
        if not this.entry then return end
        GameTooltip:SetOwner(this, "ANCHOR_RIGHT")
        GameTooltip:SetHyperlink("item:" .. this.entry .. ":0:0:0")
        GameTooltip:Show()
    end)
    b:SetScript("OnLeave", function() GameTooltip:Hide() end)
    slots[i] = b
    return b
end

-- Money: the stock small money frame, typed STATIC so it shows the vault's amount
-- (`this.staticMoney`) and ignores PLAYER_MONEY, which only the PLAYER type follows.
local money = CreateFrame("Frame", "KeldurnVaultMoney", slotView, "SmallMoneyFrameTemplate")
money.staticMoney = 0
do
    local saved = this
    this = money
    MoneyFrame_SetType("STATIC")
    this = saved
end
local function showMoney(copper)
    money.staticMoney = copper
    MoneyFrame_Update("KeldurnVaultMoney", copper)
end

-- Money dialog: the stock money input (gold, silver and copper boxes with coin icons).
local moneyDialog = dialog("KeldurnVaultMoneyDialog", 260, 110)
moneyDialog.title = label(moneyDialog, "GameFontNormal")
moneyDialog.title:SetPoint("TOP", moneyDialog, "TOP", 0, -18)
local moneyInput = CreateFrame("Frame", "KeldurnVaultMoneyInput", moneyDialog, "MoneyInputFrameTemplate")
moneyInput:SetPoint("TOP", moneyDialog, "TOP", 4, -40)
local function moneyOk()
    local copper = MoneyInputFrame_GetCopper(moneyInput)
    if copper > 0 then request(moneyDialog.verb, copper) end
    moneyDialog:Hide()
end
local moneyOkButton = button(moneyDialog, "OK", 90, moneyOk)
moneyOkButton:SetPoint("BOTTOMLEFT", moneyDialog, "BOTTOMLEFT", 30, 16)
local moneyCancel = button(moneyDialog, "Cancel", 90, function() moneyDialog:Hide() end)
moneyCancel:SetPoint("BOTTOMRIGHT", moneyDialog, "BOTTOMRIGHT", -30, 16)
-- Enter in the copper box confirms; the stock template hands it to `nextFocus` when set.
moneyInput.nextFocus = moneyOkButton
getglobal("KeldurnVaultMoneyInputCopper"):SetScript("OnEnterPressed", moneyOk)
moneyDialog:SetScript("OnHide", function() MoneyInputFrame_ClearFocus(moneyInput) end)
local function openMoney(verb, text)
    moneyDialog.verb = verb
    moneyDialog.title:SetText(text)
    MoneyInputFrame_ResetMoney(moneyInput)
    moneyDialog:Show()
    getglobal("KeldurnVaultMoneyInputGold"):SetFocus()
end

local depositMoney = button(slotView, "Deposit", 80, function() openMoney("deposit_money", "Deposit money") end)
local withdrawMoney = button(slotView, "Withdraw", 80, function() openMoney("withdraw_money", "Withdraw money") end)
local options = button(frame, "Options", 80, nil)

-- ===== Options view: the current tab's icon, name and rank rights =====
local optionsView = view()
optionsView:Hide()
local draft, base = nil, nil        -- the edited copy and what the server last sent
local filledTab = nil               -- the 0-based tab whose values the fields show

local function copyRights(r)
    return {state = r.state, items = r.items, copper = r.copper}
end
local function rankName(rank)
    local name = GuildControlGetRankName and GuildControlGetRankName(rank + 1)
    if name and name ~= "" then return name end
    return RANK_NAMES[rank]
end
-- The draft's rank part, from the server's kind 3, filled once it has arrived.
local function fillRanks(into)
    if not (snapshot and snapshot.ranks) then return end
    into.rights, into.money = {}, {}
    for rank = 1, 4 do
        local r = snapshot.ranks[rank]
        if r then
            into.rights[rank] = {}
            for t = 0, 5 do
                if r.tabs[t] then into.rights[rank][t] = copyRights(r.tabs[t]) end
            end
            into.money[rank] = copyRights(r.money)
        end
    end
end
-- A refused rank setting comes back into the draft with the values the user asked for, so the
-- row shows them with the refusal and Save sends them again unless they are changed.
local function applyRefusals(d)
    if not (d.rights and snapshot.refusals) then return end
    for _, r in ipairs(snapshot.refusals) do
        local into = r.tab == MONEY_TAB and d.money[r.rank] or (d.rights[r.rank] and d.rights[r.rank][r.tab])
        if into then into.state, into.items, into.copper = r.state, r.items, r.copper end
    end
end
local function refusalFor(rank, tab)
    for _, r in ipairs(snapshot.refusals or {}) do
        if r.rank == rank and (r.tab == tab or r.tab == MONEY_TAB) then return r end
    end
end
local function newDraft(withRefusals)
    local d = {tabs = {}}
    for i, tab in ipairs(snapshot.tabs or {}) do
        d.tabs[i - 1] = {name = tab.name, icon = tab.icon}
    end
    fillRanks(d)
    if withRefusals then applyRefusals(d) end
    return d
end

local iconButton = CreateFrame("Button", nil, optionsView)
iconButton:SetWidth(36); iconButton:SetHeight(36)
iconButton:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD, gridTop())
iconButton.texture = iconButton:CreateTexture(nil, "ARTWORK")
iconButton.texture:SetAllPoints(iconButton)
iconButton:SetHighlightTexture("Interface\\Buttons\\ButtonHilight-Square")
iconButton:RegisterForClicks("LeftButtonUp", "RightButtonUp")
local nameBox = input(optionsView, 220, false, 31)
nameBox:SetPoint("LEFT", iconButton, "RIGHT", 10, 0)
local nameHint = label(optionsView, "GameFontDisableSmall")
nameHint:SetPoint("LEFT", nameBox, "RIGHT", 10, 0)
nameHint:SetText("Click the icon to change it.")

local header = {}
for i, text in ipairs({"Rank", "Access", "Items per day", "Gold per day"}) do
    local h = label(optionsView, "GameFontNormalSmall")
    h:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + ({0, 120, 220, 330})[i], gridTop() - 50)
    h:SetText(text)
    header[i] = h
end
local rankRows = {}
for rank = 1, 4 do
    local y = gridTop() - 68 - (rank - 1) * 28
    local row = {rank = rank}
    row.name = label(optionsView)
    row.name:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD, y - 4)
    row.name:SetWidth(112)
    row.state = button(optionsView, "", 90, nil)
    row.state:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + 120, y)
    row.items = input(optionsView, 70, true, 5)
    row.items:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + 220, y)
    row.gold = input(optionsView, 80, true, 6)
    row.gold:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + 330, y)
    row.error = label(optionsView, "GameFontRedSmall")
    row.error:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + 420, y - 5)
    rankRows[rank] = row
end
local ranksPending = label(optionsView, "GameFontDisable")
ranksPending:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD, gridTop() - 72)
ranksPending:SetText("Loading rank settings...")

local function tabRights(rank)
    local t = selectedTab - 1
    return draft.rights and draft.rights[rank] and draft.rights[rank][t]
end
-- Read the fields back into the draft for the tab they show. Done before every refill, tab
-- switch and save rather than on each keystroke, so a refill can never lose an edit.
local function collect()
    if not (draft and filledTab) then return end
    local tab = draft.tabs[filledTab]
    if tab then tab.name = nameBox:GetText() end
    if not draft.rights then return end
    for rank, row in ipairs(rankRows) do
        local r = draft.rights[rank] and draft.rights[rank][filledTab]
        if r and row.items:IsShown() then r.items = row.items:GetNumber() or 0 end
        local m = draft.money[rank]
        if m and row.gold:IsShown() then
            local gold = row.gold:GetNumber() or 0
            -- Keep the silver and copper of a limit the box shows in whole gold.
            if gold ~= math.floor(m.copper / 10000) then m.copper = gold * 10000 end
        end
    end
end
local function fillOptions()
    if not draft then return end
    local t = selectedTab - 1
    local tab = draft.tabs[t]
    iconButton.texture:SetTexture(tabIcon(tab and tab.icon))
    nameBox:SetText(tab and tab.name or "")
    local loaded = draft.rights ~= nil
    if loaded then ranksPending:Hide() else ranksPending:Show() end
    for rank, row in ipairs(rankRows) do
        local r = loaded and tabRights(rank)
        local m = loaded and draft.money[rank]
        row.name:SetText(rankName(rank))
        local refused = loaded and refusalFor(rank, t)
        row.error:SetText(refused and string.format("Refused (code 0x%02x)", refused.code) or "")
        if r and m then
            row.state:SetText(STATE_NAMES[r.state] or ("Flags " .. r.state))
            row.items:SetText(r.items)
            row.gold:SetText(math.floor(m.copper / 10000))
            row.name:Show(); row.state:Show(); row.items:Show(); row.gold:Show()
        else
            row.name:Hide(); row.state:Hide(); row.items:Hide(); row.gold:Hide()
        end
    end
    filledTab = t
end

iconButton:SetScript("OnClick", function()
    local tab = draft and draft.tabs[selectedTab - 1]
    if not tab then return end
    tab.icon = math.mod((tab.icon or 0) + 1, ICON_COUNT)
    iconButton.texture:SetTexture(tabIcon(tab.icon))
end)
for _, row in ipairs(rankRows) do
    local rank = row.rank
    row.state:SetScript("OnClick", function()
        local r = tabRights(rank)
        if not r then return end
        r.state = STATE_NEXT[r.state] or 0
        this:SetText(STATE_NAMES[r.state])
    end)
end

local function enterOptions()
    cancelHeld()
    mode = "options"
    filledTab = nil
    draft, base = newDraft(true), newDraft(false)
    request("settings")
    KeldurnVaultFrame_Render()
end
local function leaveOptions()
    draft, base, filledTab = nil, nil, nil
    mode = "slots"
    KeldurnVaultFrame_Render()
end
local function same(a, b)
    return a.state == b.state and a.items == b.items and a.copper == b.copper
end
-- Send what changed, in order: names and icons, tab rights, money limits. The client sends them
-- one at a time, each after the server's answer to the one before.
local function saveOptions()
    if not draft then return end
    collect()
    for t, tab in pairs(draft.tabs) do
        local was = base.tabs[t]
        local name = tab.name or ""
        if name ~= "" and (name ~= was.name or tab.icon ~= was.icon) then
            request("rename", t, name, tab.icon)
        end
    end
    if draft.rights and base.rights then
        for rank = 1, 4 do
            for t = 0, 5 do
                local now, was = draft.rights[rank] and draft.rights[rank][t], base.rights[rank] and base.rights[rank][t]
                if now and was and draft.tabs[t] and not same(now, was) then
                    request("rights", rank, t, now.state, now.items, now.copper)
                end
            end
            local now, was = draft.money[rank], base.money[rank]
            if now and was and not same(now, was) then
                request("rights", rank, MONEY_TAB, now.state, now.items, now.copper)
            end
        end
    end
    leaveOptions()
end

StaticPopupDialogs = StaticPopupDialogs or {}
StaticPopupDialogs["KELDURN_VAULT_BUY_TAB"] = {
    text = "Buy a new vault tab for %s?",
    button1 = YES or "Yes",
    button2 = NO or "No",
    OnAccept = function() request("buy_tab") end,
    timeout = 0,
    whileDead = 1,
    hideOnEscape = 1,
}
local buyTab = button(optionsView, "Buy tab", 130, function()
    if snapshot and snapshot.tab_price then
        StaticPopup_Show("KELDURN_VAULT_BUY_TAB", moneyText(snapshot.tab_price))
    end
end)
buyTab:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD, gridTop() - 68 - 4 * 28 - 12)
local logTab = nil
local function openLog(tab)
    collect()
    logTab = tab
    mode = "log"
    request("log", tab)
    KeldurnVaultFrame_Render()
end
local itemsLog = button(optionsView, "Items log", 100, function() openLog(selectedTab - 1) end)
itemsLog:SetPoint("LEFT", buyTab, "RIGHT", 8, 0)
local goldLog = button(optionsView, "Gold log", 100, function() openLog(MONEY_TAB) end)
goldLog:SetPoint("LEFT", itemsLog, "RIGHT", 8, 0)
local cancelOptions = button(optionsView, "Cancel", 80, leaveOptions)
local save = button(optionsView, "Save", 80, saveOptions)

-- ===== Log view =====
local logView = view()
logView:Hide()
local LOG_LINES = 12
local logOffset = 0
local logTitle = label(logView, "GameFontNormal")
logTitle:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD, gridTop())
local logLines = {}
for i = 1, LOG_LINES do
    local l = label(logView, "GameFontHighlightSmall")
    l:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD, gridTop() - 22 - (i - 1) * 18)
    l:SetWidth(COLS * (SLOT + GAP) - GAP); l:SetHeight(18)
    logLines[i] = l
end
logView:EnableMouseWheel(true)
logView:SetScript("OnMouseWheel", function()
    logOffset = math.max(0, logOffset - (arg1 or 0) * 3)
    KeldurnVaultFrame_Render()
end)
local back = button(logView, "Back", 80, function() mode = "options"; KeldurnVaultFrame_Render() end)

local function logAction(line)
    if line.kind == 2 then
        local verb = line.deposit and "deposited" or "withdrew"
        return verb .. " " .. line.count .. " x " .. itemName(line.entry)
    elseif line.kind == 3 then
        return "deposited " .. moneyText(line.copper)
    elseif line.kind == 4 then
        return "withdrew " .. moneyText(line.copper)  -- guess: never recorded
    end
    return "event " .. line.kind .. ": " .. line.raw
end
local function renderLog()
    local log = snapshot.log
    local name = logTab == MONEY_TAB and "Gold log"
        or ("Items log: " .. ((currentTab() or {}).name or ""))
    logTitle:SetText(name)
    local lines = (log and log.tab == logTab) and log.lines or nil
    local count = lines and table.getn(lines) or 0
    logOffset = math.min(logOffset, math.max(0, count - LOG_LINES))
    for i, l in ipairs(logLines) do
        local line = lines and lines[i + logOffset]
        if line then
            l:SetText(date("%m-%d %H:%M", line.time) .. "   " .. line.player .. "   " .. logAction(line))
        elseif i == 1 then
            l:SetText(lines and "No entries." or "Loading...")
        else
            l:SetText("")
        end
    end
end

-- ===== Layout and render =====
local function layout()
    local width = PAD * 2 + COLS * SLOT + (COLS - 1) * GAP
    local bottom = gridTop() - rows * (SLOT + GAP) - 6
    frame:SetWidth(width)
    frame:SetHeight(-bottom + 34 + 22)
    money:ClearAllPoints()
    money:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + 4, bottom - 4)
    depositMoney:ClearAllPoints()
    depositMoney:SetPoint("TOPLEFT", frame, "TOPLEFT", PAD + 170, bottom)
    withdrawMoney:ClearAllPoints()
    withdrawMoney:SetPoint("LEFT", depositMoney, "RIGHT", 6, 0)
    for _, b in ipairs({options, cancelOptions, back}) do
        b:ClearAllPoints()
        b:SetPoint("BOTTOMRIGHT", frame, "BOTTOMRIGHT", -16, 16)
    end
    save:ClearAllPoints()
    save:SetPoint("RIGHT", cancelOptions, "LEFT", -6, 0)
end

local missingTextures = false

local function renderSlots(tab)
    missingTextures = false
    for i = 0, rows * COLS - 1 do
        local b = slotButton(i)
        local item = tab and tab.items[i]
        if item then
            local texture = itemTexture(item.entry)
            if not texture then missingTextures = true end
            b.entry = item.entry
            b.icon:SetTexture(texture or QUESTION)
            b.icon:SetAlpha((held and held.tab == selectedTab - 1 and held.slot == i) and 0.4 or 1)
            b.count:SetText(item.count > 1 and item.count or "")
        else
            b.entry = nil
            b.icon:SetTexture(nil)
            b.count:SetText("")
        end
        b:Show()
    end
    for i = rows * COLS, table.getn(slots) do if slots[i] then slots[i]:Hide() end end
    showMoney(snapshot.money or 0)
end

function KeldurnVaultFrame_Render()
    if not snapshot then return end
    local tabs = snapshot.tabs or {}
    local count = table.getn(tabs)
    if selectedTab > count then selectedTab = math.max(1, count) end
    for i = 1, math.max(count, table.getn(tabButtons)) do
        local b = tabButton(i)
        local tab = tabs[i]
        if tab then
            b.icon:SetTexture(tabIcon(tab.icon))
            b.text:SetText(tab.name)
            if i == selectedTab then b:SetBackdropColor(0.5, 0.4, 0.1, 0.9)
            else b:SetBackdropColor(0, 0, 0, 0.6) end
            b:Show()
        else
            b:Hide()
        end
    end
    local tab = tabs[selectedTab]
    local highest = -1
    if tab then for slot in pairs(tab.items) do if slot > highest then highest = slot end end end
    rows = math.max(ROWS, math.floor(highest / COLS) + 1)
    layout()
    if mode == "slots" then
        slotView:Show(); optionsView:Hide(); logView:Hide(); options:Show()
        renderSlots(tab)
    elseif mode == "options" then
        slotView:Hide(); optionsView:Show(); logView:Hide(); options:Hide()
        collect()
        if draft and not draft.rights and snapshot.ranks then
            fillRanks(draft); fillRanks(base); applyRefusals(draft)
        end
        buyTab:SetText("Buy tab " .. moneyText(snapshot.tab_price or 0))
        fillOptions()
    else
        slotView:Hide(); optionsView:Hide(); logView:Show(); options:Hide()
        renderLog()
    end
    notice:SetText(snapshot.notice or "")
    -- The hold survives a tab switch (to put the item down on another tab), not its item leaving.
    local heldTab = held and tabs[held.tab + 1]
    if held and (mode ~= "slots" or not (heldTab and heldTab.items[held.slot])) then
        cancelHeld()
    end
end

options:SetScript("OnClick", enterOptions)

frame:SetScript("OnHide", function()
    moneyDialog:Hide(); cancelHeld()
    StaticPopup_Hide("KELDURN_VAULT_BUY_TAB")
    draft, base, filledTab, mode = nil, nil, nil, "slots"
    if not closingFromServer then request("close") end
end)

-- With a vault item held, bag addons ask whether something is on the cursor before treating a
-- click on an empty bag slot as a put-down; the hold answers for the engine cursor.
local origHasItem = CursorHasItem
function CursorHasItem()
    if held then return 1 end
    return origHasItem()
end
-- A bag addon's own failure paths clear the cursor; that drops the hold too.
local origClear = ClearCursor
function ClearCursor()
    if held then cancelHeld() return end
    return origClear()
end
-- Remember which bag slot an item came from, for a drop on a vault slot; with a vault item held,
-- a bag slot click places it there instead. Stock bags, pfUI's (stock item button template) and
-- Bagshui's (its put-down picks an empty slot, then calls this) all end here.
local origPickup = PickupContainerItem
function PickupContainerItem(bag, slot)
    if held then
        if GetContainerItemInfo(bag, slot) then
            notice:SetText("Choose an empty bag slot.")
            return
        end
        request("withdraw", held.tab, held.slot, bag, slot)
        cancelHeld()
        return
    end
    origPickup(bag, slot)
    if CursorHasItem() then lastPickup = {bag, slot} else lastPickup = nil end
end
-- A right click on a bag item (stock bags and bag addons alike end here) deposits it while the
-- vault shows its slots, as the stock bank's right click stores into the bank; with a vault item
-- held it drops the hold.
local origUse = UseContainerItem
function UseContainerItem(bag, slot, onSelf)
    if held then cancelHeld(); return end
    if frame:IsShown() and mode == "slots" and snapshot and snapshot.open and bag and bag >= 0 and bag <= 4 then
        deposit(bag, slot, nil)
        return
    end
    return origUse(bag, slot, onSelf)
end

local driver = CreateFrame("Frame", "KeldurnVaultDriver", UIParent)
local textureRetry = 0
driver:SetScript("OnUpdate", function()
    if not KeldurnVaultSnapshot then return end
    local fresh = KeldurnVaultSnapshot(generation)
    if fresh then
        snapshot, generation = fresh, fresh.generation
        if snapshot.open then
            if not frame:IsShown() then selectedTab = 1; mode = "slots"; frame:Show() end
            KeldurnVaultFrame_Render()
        elseif frame:IsShown() then
            closingFromServer = true
            frame:Hide()
            closingFromServer = false
        end
    elseif missingTextures and mode == "slots" and frame:IsShown() then
        textureRetry = textureRetry + (arg1 or 0)
        if textureRetry > 1 then textureRetry = 0; KeldurnVaultFrame_Render() end
    end
end)

SLASH_KELDURNVAULT1 = "/kvault"
SlashCmdList.KELDURNVAULT = function()
    if frame:IsShown() then frame:Hide() end
end
frame.slots = slots; frame.tabs = tabButtons; frame.money = money; frame.moneyInput = moneyInput
frame.held = heldMarker; frame.moneyDialog = moneyDialog; frame.depositMoney = depositMoney
frame.withdrawMoney = withdrawMoney; frame.options = options; frame.notice = notice
frame.optionsView = optionsView; frame.logView = logView; frame.slotView = slotView
frame.iconButton = iconButton; frame.nameBox = nameBox; frame.rankRows = rankRows
frame.buyTab = buyTab; frame.itemsLog = itemsLog; frame.goldLog = goldLog
frame.save = save; frame.cancelOptions = cancelOptions; frame.back = back; frame.logLines = logLines
