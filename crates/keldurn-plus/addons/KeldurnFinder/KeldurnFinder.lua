-- Original desktop UI. Every gameplay action is a request to the server.
-- Three tabs: a solo dungeon queue (your own roles, up to three dungeons or Random), a party
-- search (the roles your party still needs, one dungeon) and battlegrounds. The two dungeon
-- tabs keep separate choices because their checkboxes mean different things.
local snapshot, elapsed = {}, 0
local frame = CreateFrame("Frame", "KeldurnFinderFrame", UIParent)
frame:SetWidth(520); frame:SetHeight(580)
frame:SetPoint("CENTER", UIParent, "CENTER", 0, 0)
frame:SetFrameStrata("DIALOG"); frame:EnableMouse(true); frame:SetMovable(true)
frame:RegisterForDrag("LeftButton")
frame:SetScript("OnDragStart", function() this:StartMoving() end)
frame:SetScript("OnDragStop", function() this:StopMovingOrSizing() end)
frame:SetBackdrop({bgFile="Interface\\DialogFrame\\UI-DialogBox-Background",
    edgeFile="Interface\\DialogFrame\\UI-DialogBox-Border", tile=true, tileSize=32,
    edgeSize=32, insets={left=11,right=12,top=12,bottom=11}})
frame:Hide()
table.insert(UISpecialFrames, "KeldurnFinderFrame")

local function label(parent, x, y, width, height)
    local text = parent:CreateFontString(nil, "OVERLAY", "GameFontHighlight")
    text:SetPoint("TOPLEFT", parent, "TOPLEFT", x, y)
    text:SetWidth(width); text:SetHeight(height); text:SetJustifyH("LEFT")
    return text
end
local function button(parent, text, x, y, width, click)
    local b = CreateFrame("Button", nil, parent, "UIPanelButtonTemplate")
    b:SetWidth(width); b:SetHeight(24); b:SetPoint("TOPLEFT", parent, "TOPLEFT", x, y)
    b:SetText(text); b:SetScript("OnClick", click)
    return b
end
local function enabled(b, yes) if yes then b:Enable() else b:Disable() end end
local function has(mask, bit) return math.mod(math.floor((mask or 0) / bit), 2) == 1 end
local function count(set) local n=0; for _ in pairs(set) do n=n+1 end; return n end

local title = label(frame, 24, -20, 440, 22)
title:SetText("Keldurn — Dungeon finder")
button(frame, "X", 466, -18, 30, function() frame:Hide() end)

-- Shared by both dungeon tabs: the server's queue status, notices and travel.
local dungeons = CreateFrame("Frame", nil, frame)
dungeons:SetAllPoints(frame)
local status = label(dungeons, 24, -84, 472, 40)
local notice = label(dungeons, 24, -456, 472, 50)
local localNotice, localNoticeUntil
local function showLocal(text)
    localNotice=text; localNoticeUntil=GetTime()+4
    notice:SetText(text)
end
local function request(action, args)
    if not KeldurnFinderAction then showLocal("Finder is unavailable."); return end
    local ok, reason = KeldurnFinderAction(action, args)
    if not ok then showLocal(reason or "Request refused.") else localNotice=nil end
end
local leave = button(dungeons, "Leave queue", 144, -510, 112, function() request("leave") end)
local enter = button(dungeons, "Enter dungeon", 264, -510, 112, function() request("enter") end)
local back = button(dungeons, "Return", 384, -510, 112, function() request("return") end)

-- One dungeon tab: a hint, three role checkboxes, a paged dungeon list and its own choices.
local function dungeonPanel(hint, roleCaption, listCaption)
    local panel = CreateFrame("Frame", nil, dungeons)
    panel:SetAllPoints(dungeons)
    panel.hint = label(panel, 24, -126, 472, 22)
    panel.hint:SetText(hint)
    label(panel, 24, -152, 84, 24):SetText(roleCaption)
    panel.listCaption = label(panel, 24, -182, 472, 22)
    panel.listCaption:SetText(listCaption)
    panel.selected, panel.offset, panel.entries = {}, 0, {}
    panel.roles, panel.rows = {}, {}
    for i, name in ipairs({"Tank", "Healer", "Damage"}) do
        local bit = ({1, 2, 4})[i]
        local b = CreateFrame("CheckButton", nil, panel, "UICheckButtonTemplate")
        b:SetWidth(24); b:SetHeight(24); b:SetPoint("TOPLEFT", panel, "TOPLEFT", 110 + (i-1)*130, -152)
        label(panel, 138 + (i-1)*130, -152, 96, 24):SetText(name)
        b:SetScript("OnClick", function()
            if has(panel.roleMask, bit) then panel.roleMask=panel.roleMask-bit else panel.roleMask=panel.roleMask+bit end
        end)
        panel.roles[i] = {button=b, bit=bit}
    end
    for i=1,8 do
        local b = CreateFrame("CheckButton", nil, panel, "UICheckButtonTemplate")
        b:SetWidth(24); b:SetHeight(24); b:SetPoint("TOPLEFT", panel, "TOPLEFT", 24, -208-(i-1)*27)
        local row = {button=b, text=label(panel, 53, -208-(i-1)*27, 414, 24)}
        b:SetScript("OnClick", function()
            if row.id then panel.choose(row.id, this) end
        end)
        panel.rows[i]=row
    end
    button(panel, "Previous", 24, -428, 96, function() panel.offset=math.max(0, panel.offset-8) end)
    button(panel, "Next", 128, -428, 96, function()
        if panel.offset+8 < table.getn(panel.entries) then panel.offset=panel.offset+8 end
    end)
    return panel
end

-- Solo: the roles you can play (your class decides), up to three dungeons or Random alone.
local solo = dungeonPanel("Queue alone: pick the roles you can play and up to three dungeons, or Random.",
    "Your role:", "Choose up to three dungeons (or Random).")
solo.roleMask = 4
function solo.choose(id, b)
    local selected = solo.selected
    if selected[id] then selected[id]=nil; return end
    if count(selected) >= 3 then showLocal("Select at most three dungeons."); b:SetChecked(false); return end
    if id == 0 then solo.selected={} else selected[0]=nil end
    solo.selected[id]=true
end
solo.queue = button(solo, "Join queue", 24, -510, 112, function()
    local ids={}
    for id in pairs(solo.selected) do table.insert(ids,id) end
    table.sort(ids)
    request("join", {roles=solo.roleMask, dungeons=ids})
end)

-- Party: the leader picks the roles still missing and one destination; the server fills them.
local party = dungeonPanel("Fill your party: pick the roles it still needs and one dungeon.",
    "Find:", "Choose one dungeon for the party.")
party.roleMask = 0
function party.choose(id)
    if party.selected[id] then party.selected[id]=nil; return end
    party.selected={[id]=true}
end
local function partyNeeds()
    local tank=has(party.roleMask,1) and 1 or 0
    local healer=has(party.roleMask,2) and 1 or 0
    local open=math.max(0, 5-(snapshot.party_members or 1))
    local damage=has(party.roleMask,4) and math.min(3,math.max(0,open-tank-healer)) or 0
    return tank, healer, damage, open
end
local function partyDungeon()
    for id in pairs(party.selected) do return id end
end
party.queue = button(party, "Find more", 24, -510, 112, function()
    local id=partyDungeon()
    if not id then showLocal("Choose one party dungeon."); return end
    local tank, healer, damage = partyNeeds()
    request("find_more",{dungeon=id,tank=tank,healer=healer,damage=damage})
end)
party.destination = button(party, "Set party dungeon", 24, -542, 180, function()
    local id=partyDungeon()
    if not id then showLocal("Choose one party dungeon."); return end
    request("destination",{dungeon=id})
end)
party:Hide()

frame.status=status; frame.notice=notice
frame.leave=leave; frame.enter=enter; frame.back=back
frame.solo=solo; frame.party=party

local proposal = CreateFrame("Frame", "KeldurnFinderProposal", UIParent)
proposal:SetWidth(380); proposal:SetHeight(180)
proposal:SetPoint("CENTER", UIParent, "CENTER", 0, 120)
proposal:SetFrameStrata("FULLSCREEN_DIALOG"); proposal:EnableMouse(true)
proposal:SetBackdrop({bgFile="Interface\\DialogFrame\\UI-DialogBox-Background",
    edgeFile="Interface\\DialogFrame\\UI-DialogBox-Border",tile=true,tileSize=32,edgeSize=32,
    insets={left=11,right=12,top=12,bottom=11}})
proposal:Hide()
local proposalText = label(proposal, 24, -22, 332, 88)
local accept = button(proposal, "Accept", 24, -132, 156, function()
    if snapshot.proposal then request("answer", {id=snapshot.proposal.id, accept=true}) end
end)
local decline = button(proposal, "Decline", 200, -132, 156, function()
    if snapshot.proposal then request("answer", {id=snapshot.proposal.id, accept=false}) end
end)
proposal.accept=accept; proposal.decline=decline; proposal.text=proposalText

local bg = CreateFrame("Frame", nil, frame)
bg:SetAllPoints(frame)
bg:Hide()
local bgRows = {}
local bgInfo = label(bg, 24, -84, 472, 34)
local bgNotice = label(bg, 24, -482, 472, 48)
for i = 1, 3 do
    local row = CreateFrame("Frame", nil, bg)
    row:SetWidth(472)
    row:SetHeight(82)
    row:SetPoint("TOPLEFT", bg, "TOPLEFT", 24, -134 - (i - 1) * 106)
    row.title = label(row, 0, 0, 472, 22)
    row.detail = label(row, 0, -24, 472, 24)
    row.join = button(row, "Queue solo", 0, -53, 136, function()
        if row.id then KeldurnBattlegroundAction("join", row.id) end
    end)
    row.group = button(row, "Queue as group", 145, -53, 156, function()
        if row.id then KeldurnBattlegroundAction("group", row.id) end
    end)
    row.leave = button(row, "Leave queue", 310, -53, 136, function()
        if row.id then KeldurnBattlegroundAction("leave", row.id) end
    end)
    row:Hide()
    bgRows[i] = row
end

local function watchBattlegrounds(watch)
    if KeldurnBattlegroundAction then
        KeldurnBattlegroundAction("watch", watch and 1 or 0)
    end
end

-- Tabs: "solo", "party" or "battlegrounds".
local currentTab = "solo"
local tabs = {}
local function selectTab(tab)
    currentTab = tab
    for key, t in pairs(tabs) do
        if key == tab then t:LockHighlight() else t:UnlockHighlight() end
    end
    if tab == "battlegrounds" then
        dungeons:Hide()
        bg:Show()
        title:SetText("Keldurn — Battlegrounds")
    else
        bg:Hide()
        dungeons:Show()
        if tab == "party" then solo:Hide(); party:Show() else party:Hide(); solo:Show() end
        title:SetText("Keldurn — Dungeon finder")
        -- Queue counts refresh quietly: a refusal here is not the player's doing.
        if frame:IsShown() and snapshot.available and KeldurnFinderAction then KeldurnFinderAction("counts") end
    end
    watchBattlegrounds(tab == "battlegrounds" and frame:IsShown())
end
tabs.solo = button(frame, "Dungeon: solo", 24, -50, 152, function() selectTab("solo") end)
tabs.party = button(frame, "Dungeon: party", 184, -50, 152, function() selectTab("party") end)
tabs.battlegrounds = button(frame, "Battlegrounds", 344, -50, 152, function() selectTab("battlegrounds") end)
tabs.battlegrounds:Hide()
tabs.solo:LockHighlight()
frame.tabs=tabs
function frame.SelectTab(tab) selectTab(tab) end
function frame.CurrentTab() return currentTab end

local function refreshBattlegrounds()
    local data = KeldurnBattlegroundSnapshot and KeldurnBattlegroundSnapshot()
    if not data or not data.available then
        if currentTab == "battlegrounds" then selectTab(snapshot.in_group and "party" or "solo") end
        tabs.battlegrounds:Hide()
        return
    end
    tabs.battlegrounds:Show()
    if currentTab ~= "battlegrounds" or not frame:IsShown() then return end

    local hour = ""
    if data.hour_seconds > 0 and (data.hour_state == 1 or data.hour_state == 2) then
        local minutes = math.ceil(data.hour_seconds / 60)
        if data.hour_state == 1 then
            hour = string.format("Battleground hour starts in %d min", minutes)
        else
            hour = string.format("Battleground hour ends in %d min", minutes)
        end
    end
    if table.getn(data.rows) == 0 then hour = "No battleground queues available for this bracket." end
    bgInfo:SetText(hour)
    bgNotice:SetText(data.notice or "")
    for i, row in ipairs(bgRows) do
        local entry = data.rows[i]
        row.id = entry and entry.id
        if entry then
            row.title:SetText(string.format("%s  ·  Levels %d–%d", entry.name, entry.min_level, entry.max_level))
            local detail = string.format("Alliance %d  ·  Horde %d  ·  %d active matches", entry.alliance, entry.horde, entry.running)
            if entry.queue_status == 1 then
                local waited = entry.waited_seconds
                detail = detail..string.format("  ·  Waiting %d:%02d", math.floor(waited / 60), math.mod(waited, 60))
            elseif entry.queue_status == 2 then
                detail = detail.."  ·  Invitation ready"
            elseif entry.queue_status == 3 then
                detail = detail.."  ·  In battle"
            end
            row.detail:SetText(detail)
            if data.leader then row.group:Show() else row.group:Hide() end
            enabled(row.join, entry.can_join)
            enabled(row.group, data.leader and entry.can_join)
            enabled(row.leave, entry.can_leave)
            row:Show()
        else
            row:Hide()
        end
    end
end

local function name(id)
    for _, entry in ipairs(snapshot.catalog or {}) do
        if entry.id == id then return entry.name or tostring(id) end
    end
    return "Dungeon "..tostring(id or "?")
end

-- Lists the offered dungeons on a panel, drops choices the server no longer offers and shows
-- the server's queued dungeons while a search runs.
local function refreshList(panel, ready, offers, editable, countsField)
    panel.entries={}
    if ready then
        local offered={}
        for _,entry in ipairs(snapshot.catalog or {}) do
            if entry.eligible and offers(entry) then
                table.insert(panel.entries, entry)
                offered[entry.id]=true
            end
        end
        for id in pairs(panel.selected) do if not offered[id] then panel.selected[id]=nil end end
    end
    if panel.offset >= table.getn(panel.entries) then panel.offset=0 end
    for i,row in ipairs(panel.rows) do
        local entry=panel.entries[panel.offset+i]
        row.id=entry and entry.id
        if entry then
            row.button:Show(); row.text:Show()
            local checked=panel.selected[entry.id]
            if snapshot.queued then
                checked=false
                for _, id in ipairs(snapshot.queued_dungeons or {}) do if id == entry.id then checked=true end end
            end
            row.button:SetChecked(checked and true or false)
            enabled(row.button,editable)
            local levels=entry.id == 0 and "" or ("["..(entry.min_level or 0).." - "..(entry.max_level or 0).."] ")
            row.text:SetText(levels..(entry.name or tostring(entry.id)).."\n"..(entry[countsField] or ""))
        else row.button:Hide(); row.text:Hide() end
    end
end

local wasInGroup
local function refresh()
    if KeldurnFinderSnapshot then snapshot=KeldurnFinderSnapshot() or {} else snapshot={} end
    local ready=snapshot.available
    local inGroup=snapshot.in_group and true or false
    -- Joining or leaving a party moves the finder to the tab that now applies.
    if ready and inGroup ~= wasInGroup and currentTab ~= "battlegrounds" then
        selectTab(inGroup and "party" or "solo")
    end
    if ready then wasInGroup=inGroup end
    status:SetText(snapshot.status_text or (ready and "Ready" or "Waiting for the server's dungeon finder."))
    local idle=ready and not snapshot.busy and not snapshot.queued and not snapshot.proposal
        and not snapshot.queue_locked

    -- Solo: only the roles your class may queue as.
    local allowed=snapshot.roles_allowed or 0
    if ready then
        for _, role in ipairs(solo.roles) do
            if has(solo.roleMask, role.bit) and not has(allowed, role.bit) then solo.roleMask=solo.roleMask-role.bit end
        end
    end
    local soloOpen=ready and not snapshot.queued and not inGroup
    for _, role in ipairs(solo.roles) do
        role.button:SetChecked(has(snapshot.queued and not inGroup and snapshot.queue_roles or solo.roleMask, role.bit))
        enabled(role.button, soloOpen and has(allowed, role.bit))
    end
    refreshList(solo, ready, function() return true end, soloOpen, "solo_text")
    if inGroup then
        solo.hint:SetText("You are in a party: use the party tab, or leave the party to queue alone.")
    else
        solo.hint:SetText("Queue alone: pick the roles you can play and up to three dungeons, or Random.")
    end
    enabled(solo.queue, idle and not inGroup)

    -- Party: any role may be missing, whatever the leader's class.
    local leads=inGroup and snapshot.leader and not snapshot.raid
    local partyOpen=ready and leads and not snapshot.queued
    for _, role in ipairs(party.roles) do
        role.button:SetChecked(has(party.roleMask, role.bit))
        enabled(role.button, partyOpen)
    end
    refreshList(party, ready, function(entry) return entry.id ~= 0 end, partyOpen, "group_text")
    if not inGroup then
        party.hint:SetText("Join a party to search for players as a group.")
    elseif snapshot.raid then
        party.hint:SetText("Group search is not available in a raid.")
    elseif not snapshot.leader then
        party.hint:SetText("Only the party leader can search for players.")
    else
        party.hint:SetText("Fill your party: pick the roles it still needs and one dungeon.")
    end
    if inGroup then
        local tank, healer, damage, open = partyNeeds()
        party.listCaption:SetText(string.format(
            "Choose one dungeon. Open slots: %d · search for Tank: %d, Heal: %d, DD: %d.",
            open, tank, healer, damage))
    else
        party.listCaption:SetText("Choose one dungeon for the party.")
    end
    enabled(party.queue, idle and leads and party.roleMask ~= 0)
    enabled(party.destination, ready and not snapshot.busy and leads and not snapshot.queued)

    enabled(leave,ready and not snapshot.busy and snapshot.queued)
    enabled(enter,ready and not snapshot.busy and snapshot.can_enter)
    enabled(back,ready and not snapshot.busy and snapshot.can_return)
    if localNotice and GetTime() > localNoticeUntil then localNotice=nil end
    notice:SetText(localNotice or snapshot.notice or "")
    local p=snapshot.proposal
    if ready and p then
        proposalText:SetText("Group found: "..name(p.dungeon).."\nRole: "..(p.role_text or tostring(p.role))..
            "\nConfirm within "..(p.seconds or 0).." seconds.")
        enabled(accept,not p.answered); enabled(decline,not p.answered)
        proposal:Show()
    else proposal:Hide() end
    if snapshot.completion and not snapshot.notice and not localNotice then
        local c=snapshot.completion
        notice:SetText("Completed: "..name(c.dungeon).."\nBags: "..(c.bags or 0).." · Insignias: "..(c.insignias or 0))
    end
end
local function toggle()
    if frame:IsShown() then frame:Hide() else frame:Show(); refresh(); refreshBattlegrounds() end
end

-- Realm Call to Arms links carry one role and a finder selection (0 for Random).
local previousSetItemRef = SetItemRef
function SetItemRef(link, text, mouseButton)
    if type(link) ~= "string" or string.sub(link, 1, 11) ~= "keldurnlfg:" then
        return previousSetItemRef(link, text, mouseButton)
    end
    if mouseButton ~= "LeftButton" then return end
    local _, _, role, selection = string.find(link, "^keldurnlfg:join:([124]):(%d+)$")
    local dungeon = tonumber(selection)
    if not dungeon or dungeon > 65535 then return end

    if currentTab ~= "solo" then selectTab("solo") end
    frame:Show()
    request("call_to_arms", {role=tonumber(role), dungeon=dungeon})
    refresh()
end

-- Minimap entry point, as native Keldurn's KeldurnLFGMinimapButton (rune icon, tracking
-- border, green while searching). Dragging moves it around the minimap rim; the angle is
-- saved per character.
local minimapButton
if Minimap then
    local defaultAngle=-150
    minimapButton=CreateFrame("Button","KeldurnFinderMinimapButton",Minimap)
    local m=minimapButton
    m:SetWidth(33); m:SetHeight(33)
    m:SetFrameStrata("LOW"); m:SetFrameLevel(Minimap:GetFrameLevel()+8)
    m:EnableMouse(true); m:SetMovable(true)
    m.icon=m:CreateTexture(nil,"ARTWORK")
    m.icon:SetTexture("Interface\\Icons\\INV_Misc_Rune_06")
    m.icon:SetWidth(18); m.icon:SetHeight(18)
    m.icon:SetPoint("TOPLEFT",m,"TOPLEFT",7,-6)
    m.border=m:CreateTexture(nil,"OVERLAY")
    m.border:SetTexture("Interface\\Minimap\\MiniMap-TrackingBorder")
    m.border:SetWidth(52); m.border:SetHeight(52)
    m.border:SetPoint("TOPLEFT",m,"TOPLEFT",0,0)
    m:SetHighlightTexture("Interface\\Minimap\\UI-Minimap-ZoomButton-Highlight")
    local function place()
        local a=math.rad(KeldurnFinderMinimapAngle or defaultAngle)
        m:ClearAllPoints()
        m:SetPoint("CENTER",Minimap,"CENTER",-80*math.cos(a),80*math.sin(a))
    end
    place()
    local dragger=CreateFrame("Frame",nil,m)
    dragger:Hide()
    dragger:SetScript("OnUpdate",function()
        local mx,my=Minimap:GetCenter()
        if not mx then return end
        local scale=Minimap:GetEffectiveScale()
        local cx,cy=GetCursorPosition()
        KeldurnFinderMinimapAngle=math.deg(math.atan2(cy/scale-my,mx-cx/scale))
        place()
    end)
    m:RegisterForDrag("LeftButton")
    m:SetScript("OnDragStart",function() this:LockHighlight(); dragger:Show() end)
    m:SetScript("OnDragStop",function() this:UnlockHighlight(); dragger:Hide() end)
    m:RegisterForClicks("LeftButtonUp")
    m:SetScript("OnClick",toggle)
    m:SetScript("OnEnter",function()
        GameTooltip:SetOwner(this,"ANCHOR_BOTTOMLEFT")
        GameTooltip:SetText("Dungeon Finder")
        if snapshot.status_text then GameTooltip:AddLine(snapshot.status_text,1,1,1,1) end
        GameTooltip:AddLine("Click to open. Drag to move.",.7,.7,.7)
        GameTooltip:Show()
    end)
    m:SetScript("OnLeave",function() GameTooltip:Hide() end)
    -- Saved variables arrive after this file runs (ADDON_LOADED), so place it again then.
    m:RegisterEvent("ADDON_LOADED")
    m:SetScript("OnEvent",function()
        if arg1=="KeldurnFinder" then place(); this:UnregisterEvent("ADDON_LOADED") end
    end)
end
local ticker=CreateFrame("Frame")
local countElapsed=0
frame:SetScript("OnShow",function()
    countElapsed=0
    watchBattlegrounds(currentTab == "battlegrounds")
    if currentTab ~= "battlegrounds" and snapshot.available then request("counts") end
end)
frame:SetScript("OnHide", function() watchBattlegrounds(false) end)
ticker:SetScript("OnUpdate",function()
    elapsed=elapsed+arg1
    if frame:IsShown() and currentTab ~= "battlegrounds" and snapshot.available then
        countElapsed=countElapsed+arg1
        if countElapsed >= 10 then countElapsed=0; request("counts") end
    end
    if elapsed >= .25 then
        elapsed=0; refresh(); refreshBattlegrounds()
        if minimapButton then
            if snapshot.queued or snapshot.proposal then minimapButton.icon:SetVertexColor(.4,1,.4)
            else minimapButton.icon:SetVertexColor(1,1,1) end
        end
    end
end)
SLASH_KELDURNFINDER1="/kfinder"
SlashCmdList["KELDURNFINDER"]=toggle
