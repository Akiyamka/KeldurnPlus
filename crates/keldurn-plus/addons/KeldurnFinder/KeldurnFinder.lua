-- Original desktop UI. Every gameplay action is a request to the server.
local selected, roleMask, offset = {}, 4, 0
local snapshot, elapsed = {}, 0
local availableDungeons = {}
local frame = CreateFrame("Frame", "KeldurnFinderFrame", UIParent)
frame:SetWidth(520); frame:SetHeight(550)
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
local title = label(frame, 24, -20, 440, 22)
title:SetText("Keldurn — Dungeon finder")
button(frame, "X", 466, -18, 30, function() frame:Hide() end)
local dungeons = CreateFrame("Frame", nil, frame)
dungeons:SetAllPoints(frame)
local status = label(dungeons, 24, -58, 472, 46)
local notice = label(dungeons, 24, -410, 472, 50)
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
local function has(mask, bit) return math.mod(math.floor((mask or 0) / bit), 2) == 1 end
local roles = {}
for i, name in ipairs({"Tank", "Healer", "Damage"}) do
    local bit = ({1, 2, 4})[i]
    local b = CreateFrame("CheckButton", nil, dungeons, "UICheckButtonTemplate")
    b:SetWidth(24); b:SetHeight(24); b:SetPoint("TOPLEFT", dungeons, "TOPLEFT", 24 + (i-1)*150, -108)
    label(dungeons, 52 + (i-1)*150, -108, 110, 24):SetText(name)
    b:SetScript("OnClick", function()
        if has(roleMask, bit) then roleMask=roleMask-bit else roleMask=roleMask+bit end
    end)
    roles[i] = {button=b, bit=bit}
end
label(dungeons, 24, -142, 430, 22):SetText("Choose up to three dungeons (or Random).")
local rows = {}
for i=1,8 do
    local b = CreateFrame("CheckButton", nil, dungeons, "UICheckButtonTemplate")
    b:SetWidth(24); b:SetHeight(24); b:SetPoint("TOPLEFT", dungeons, "TOPLEFT", 24, -168-(i-1)*27)
    local text = label(dungeons, 53, -168-(i-1)*27, 414, 24)
    local row = {button=b, text=text}
    b:SetScript("OnClick", function()
        local id = row.id
        if not id then return end
        if selected[id] then selected[id]=nil; return end
        local count=0
        for _ in pairs(selected) do count=count+1 end
        if count >= 3 then showLocal("Select at most three dungeons."); this:SetChecked(false); return end
        if snapshot.in_group then
            if id == 0 then showLocal("Choose a specific party dungeon."); this:SetChecked(false); return end
            selected={}
        elseif id == 0 then selected={} else selected[0]=nil end
        selected[id]=true
    end)
    rows[i]=row
end
button(dungeons, "Previous", 24, -384, 96, function() offset=math.max(0, offset-8) end)
button(dungeons, "Next", 128, -384, 96, function()
    if offset+8 < table.getn(availableDungeons) then offset=offset+8 end
end)
local queue = button(dungeons, "Join queue", 24, -464, 112, function()
    local ids={}
    for id in pairs(selected) do table.insert(ids,id) end
    table.sort(ids)
    if snapshot.in_group then
        if table.getn(ids) ~= 1 then showLocal("Choose one party dungeon."); return end
        local tank=has(roleMask,1) and 1 or 0
        local healer=has(roleMask,2) and 1 or 0
        local damage=has(roleMask,4) and math.min(3,math.max(0,5-(snapshot.party_members or 1)-tank-healer)) or 0
        request("find_more",{dungeon=ids[1],tank=tank,healer=healer,damage=damage})
    else request("join", {roles=roleMask, dungeons=ids}) end
end)
local leave = button(dungeons, "Leave queue", 144, -464, 112, function() request("leave") end)
local enter = button(dungeons, "Enter dungeon", 264, -464, 112, function() request("enter") end)
local back = button(dungeons, "Return", 384, -464, 112, function() request("return") end)
frame.queue=queue; frame.leave=leave; frame.enter=enter; frame.back=back
frame.status=status; frame.notice=notice; frame.rows=rows
frame.roles=roles
local destination=button(dungeons,"Set party dungeon",24,-510,180,function()
    local id,count=nil,0
    for selectedId in pairs(selected) do id=selectedId; count=count+1 end
    if count ~= 1 then showLocal("Choose one party dungeon."); return end
    request("destination",{dungeon=id})
end)
frame.destination=destination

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
local function enabled(b, yes) if yes then b:Enable() else b:Disable() end end
local bg = CreateFrame("Frame", nil, frame)
bg:SetAllPoints(frame)
bg:Hide()
local bgRows = {}
local bgInfo = label(bg, 24, -64, 472, 34)
local bgNotice = label(bg, 24, -452, 472, 48)
for i = 1, 3 do
    local row = CreateFrame("Frame", nil, bg)
    row:SetWidth(472)
    row:SetHeight(82)
    row:SetPoint("TOPLEFT", bg, "TOPLEFT", 24, -114 - (i - 1) * 106)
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

local battlegroundsSelected = false
local bgTab
local function watchBattlegrounds(watch)
    if KeldurnBattlegroundAction then
        KeldurnBattlegroundAction("watch", watch and 1 or 0)
    end
end

local function selectBattlegrounds(selectedTab)
    battlegroundsSelected = selectedTab
    if selectedTab then
        dungeons:Hide()
        bg:Show()
        title:SetText("Keldurn — Battlegrounds")
        bgTab:SetText("Dungeons")
    else
        bg:Hide()
        dungeons:Show()
        title:SetText("Keldurn — Dungeon finder")
        bgTab:SetText("Battlegrounds")
        if frame:IsShown() and snapshot.available then request("counts") end
    end
    watchBattlegrounds(selectedTab and frame:IsShown())
end

bgTab = button(frame, "Battlegrounds", 310, -18, 142, function()
    selectBattlegrounds(not battlegroundsSelected)
end)
bgTab:Hide()

local function refreshBattlegrounds()
    local data = KeldurnBattlegroundSnapshot and KeldurnBattlegroundSnapshot()
    if not data or not data.available then
        if battlegroundsSelected then selectBattlegrounds(false) end
        bgTab:Hide()
        return
    end
    bgTab:Show()
    if not battlegroundsSelected or not frame:IsShown() then return end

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
local function refresh()
    if KeldurnFinderSnapshot then snapshot=KeldurnFinderSnapshot() or {} else snapshot={} end
    local ready=snapshot.available
    availableDungeons={}
    if ready then
        local offered={}
        for _,entry in ipairs(snapshot.catalog or {}) do
            if entry.eligible and (not snapshot.in_group or entry.id ~= 0) then
                table.insert(availableDungeons, entry)
                offered[entry.id]=true
            end
        end
        for id in pairs(selected) do if not offered[id] then selected[id]=nil end end
    end
    status:SetText(snapshot.status_text or (ready and "Ready" or "Waiting for the server's dungeon finder."))
    for _, role in ipairs(roles) do
        role.button:SetChecked(has(snapshot.queued and snapshot.queue_roles or roleMask,role.bit))
        enabled(role.button,ready and not snapshot.queued and has(snapshot.in_group and 7 or (snapshot.roles_allowed or 0),role.bit))
    end
    if offset >= table.getn(availableDungeons) then offset=0 end
    for i,row in ipairs(rows) do
        local entry=availableDungeons[offset+i]
        row.id=entry and entry.id
        if entry then
            row.button:Show(); row.text:Show()
            local checked=selected[entry.id]
            if snapshot.queued then
                checked=false
                for _, id in ipairs(snapshot.queued_dungeons or {}) do if id == entry.id then checked=true end end
            end
            row.button:SetChecked(checked and true or false)
            enabled(row.button,not snapshot.queued)
            local levels=entry.id == 0 and "" or ("  "..(entry.min_level or 0).."–"..(entry.max_level or 0))
            row.text:SetText((entry.name or tostring(entry.id))..levels.."\n"..(entry.queue_text or ""))
        else row.button:Hide(); row.text:Hide() end
    end
    enabled(queue,ready and not snapshot.busy and not snapshot.queued and not snapshot.proposal)
    enabled(leave,ready and not snapshot.busy and snapshot.queued)
    enabled(enter,ready and not snapshot.busy and snapshot.can_enter)
    enabled(back,ready and not snapshot.busy and snapshot.can_return)
    queue:SetText(snapshot.in_group and "Find more" or "Join queue")
    enabled(queue,ready and not snapshot.busy and not snapshot.queue_locked and not snapshot.queued and not snapshot.proposal and not snapshot.raid and (not snapshot.in_group or snapshot.leader))
    if snapshot.in_group then destination:Show() else destination:Hide() end
    enabled(destination,ready and not snapshot.busy and snapshot.leader and not snapshot.queued)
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

    if battlegroundsSelected then selectBattlegrounds(false) end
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
    watchBattlegrounds(battlegroundsSelected)
    if not battlegroundsSelected and snapshot.available then request("counts") end
end)
frame:SetScript("OnHide", function() watchBattlegrounds(false) end)
ticker:SetScript("OnUpdate",function()
    elapsed=elapsed+arg1
    if frame:IsShown() and not battlegroundsSelected and snapshot.available then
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
