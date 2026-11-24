-- The talking head: the speaker's portrait, name and quest, the line's time, what waits in the
-- queue, and the subtitles of the phrase being spoken (the pack's cues: c[key] = { {start, text}, ... }).
-- Subtitles are Russian, so they use ARIALN, the one client font with Cyrillic; the rest is the
-- server's English and keeps the game fonts.
local KN = KeldurnNarrator

local SUB_FONT = "Fonts\\ARIALN.TTF"
local NARRATOR_ICON = "Interface\\Icons\\INV_Misc_Book_09"
local TICK = 0.1         -- seconds between redraws while a line plays
local LINGER = 1.0       -- seconds the window stays after the queue runs dry
local HEAD_DEFAULTS = { shown = true, locked = false, scale = 0.8, subs = true,
                        point = "BOTTOM", relPoint = "BOTTOM", x = 0, y = 190 }

local head = CreateFrame("Frame", "KeldurnNarratorHead", UIParent)
head:SetWidth(470)
head:SetHeight(96)
head:SetFrameStrata("MEDIUM")
head:SetClampedToScreen(true)
head:SetBackdrop({
    bgFile = "Interface\\Tooltips\\UI-Tooltip-Background",
    edgeFile = "Interface\\Tooltips\\UI-Tooltip-Border",
    tile = true, tileSize = 16, edgeSize = 16,
    insets = { left = 4, right = 4, top = 4, bottom = 4 },
})
head:SetBackdropColor(0, 0, 0, 0.85)
head:SetBackdropBorderColor(0.75, 0.6, 0.35, 1)
head:SetMovable(true)
head:EnableMouse(true)
head:RegisterForDrag("LeftButton")
head:Hide()

-- Portrait: the speaker's model, or the narrator's book when nobody is at hand.
local frameBg = head:CreateTexture(nil, "BACKGROUND")
frameBg:SetWidth(80)
frameBg:SetHeight(80)
frameBg:SetPoint("LEFT", head, "LEFT", 8, 0)
frameBg:SetTexture(0.08, 0.06, 0.04, 1)

local model = CreateFrame("PlayerModel", nil, head)
model:SetWidth(78)
model:SetHeight(78)
model:SetPoint("CENTER", frameBg, "CENTER", 0, 0)

local icon = head:CreateTexture(nil, "ARTWORK")
icon:SetWidth(64)
icon:SetHeight(64)
icon:SetPoint("CENTER", frameBg, "CENTER", 0, 0)
icon:SetTexture(NARRATOR_ICON)

local nameText = head:CreateFontString(nil, "OVERLAY", "GameFontNormal")
nameText:SetPoint("TOPLEFT", frameBg, "TOPRIGHT", 10, -2)
nameText:SetJustifyH("LEFT")

local titleText = head:CreateFontString(nil, "OVERLAY", "GameFontHighlightSmall")
titleText:SetPoint("LEFT", nameText, "RIGHT", 8, 0)
titleText:SetPoint("RIGHT", head, "RIGHT", -64, 0)
titleText:SetJustifyH("LEFT")
titleText:SetTextColor(0.75, 0.75, 0.75)

local subText = head:CreateFontString(nil, "OVERLAY")
subText:SetFont(SUB_FONT, 15)
subText:SetPoint("TOPLEFT", nameText, "BOTTOMLEFT", 0, -4)
subText:SetWidth(360)
subText:SetHeight(46)
subText:SetJustifyH("LEFT")
subText:SetJustifyV("TOP")
subText:SetTextColor(1, 1, 1)

local bar = CreateFrame("StatusBar", nil, head)
bar:SetPoint("BOTTOMLEFT", frameBg, "BOTTOMRIGHT", 10, 2)
bar:SetWidth(270)
bar:SetHeight(6)
bar:SetStatusBarTexture("Interface\\TargetingFrame\\UI-StatusBar")
bar:SetStatusBarColor(0.85, 0.65, 0.2)
bar:SetMinMaxValues(0, 1)
bar:SetValue(0)
local barBg = bar:CreateTexture(nil, "BACKGROUND")
barBg:SetAllPoints(bar)
barBg:SetTexture(0.2, 0.2, 0.2, 0.8)

local timeText = head:CreateFontString(nil, "OVERLAY", "GameFontHighlightSmall")
timeText:SetPoint("LEFT", bar, "RIGHT", 8, 0)

local queueText = head:CreateFontString(nil, "OVERLAY", "GameFontNormalSmall")
queueText:SetPoint("LEFT", timeText, "RIGHT", 10, 0)

-- The parts other files and checks reach by name.
head.subtitle, head.name, head.title, head.time, head.queue = subText, nameText, titleText, timeText, queueText

local close = CreateFrame("Button", nil, head, "UIPanelCloseButton")
close:SetPoint("TOPRIGHT", head, "TOPRIGHT", 0, 0)
close:SetScript("OnClick", function() KN.Stop(true) end)

-- Pause / resume, left of the close button; hidden on a client without the pause verbs.
local pauseButton = CreateFrame("Button", nil, head, "UIPanelButtonTemplate")
pauseButton:SetWidth(30)
pauseButton:SetHeight(20)
pauseButton:SetPoint("RIGHT", close, "LEFT", 2, 0)
-- "||" is the escape for one "|" in game text: four draw two.
pauseButton:SetText("||||")
pauseButton:SetScript("OnClick", function() KN.TogglePause() end)
pauseButton:SetScript("OnEnter", function()
    GameTooltip:SetOwner(this, "ANCHOR_TOP")
    GameTooltip:AddLine(KN.IsPaused() and "Resume" or "Pause")
    GameTooltip:Show()
end)
pauseButton:SetScript("OnLeave", function() GameTooltip:Hide() end)

-- Next: shown only while another line waits in the queue.
local nextButton = CreateFrame("Button", nil, head, "UIPanelButtonTemplate")
nextButton:SetWidth(30)
nextButton:SetHeight(20)
nextButton:SetPoint("RIGHT", pauseButton, "LEFT", 0, 0)
nextButton:SetText(">>")
nextButton:SetScript("OnClick", function() KN.Next() end)
nextButton:SetScript("OnEnter", function()
    GameTooltip:SetOwner(this, "ANCHOR_TOP")
    GameTooltip:AddLine("Next in the queue")
    GameTooltip:Show()
end)
nextButton:SetScript("OnLeave", function() GameTooltip:Hide() end)
nextButton:Hide()
head.pause, head.next = pauseButton, nextButton

local function Buttons()
    if KN.CanPause() then
        pauseButton:SetText(KN.IsPaused() and ">" or "||||")
        pauseButton:Show()
    else
        pauseButton:Hide()
    end
    if KN.QueueLength() > 0 then nextButton:Show() else nextButton:Hide() end
end

local function Clock(s)
    s = math.floor((s or 0) + 0.5)
    return math.floor(s / 60) .. ":" .. string.format("%02d", math.mod(s, 60))
end

-- The cue being spoken at `pos` seconds: the last one that has started.
local function CueAt(item, pos)
    local entry = item and item.entry
    local c = entry and type(entry.c) == "table" and entry.c
    local list = c and (c[item.key] or c.x)
    if type(list) ~= "table" then return nil end
    local text
    for i = 1, table.getn(list) do
        local cue = list[i]
        if type(cue) == "table" and tonumber(cue[1]) and tonumber(cue[1]) <= pos + 0.05 then
            text = cue[2]
        else
            break
        end
    end
    return text
end

-- Show the speaker: the panel's NPC if it is still the unit named on the line, the target if
-- that is the speaker, else the narrator's book.
local function ShowSpeaker(item)
    local unit
    if item.speaker then
        if UnitExists("npc") and UnitName("npc") == item.speaker then
            unit = "npc"
        elseif UnitExists("target") and UnitName("target") == item.speaker then
            unit = "target"
        end
    end
    if unit then
        icon:Hide()
        model:Show()
        model:SetUnit(unit)
        model:SetCamera(0)
    else
        model:Hide()
        icon:Show()
    end
end

local function Describe(item)
    if item.kind == "book" then
        local title = item.title or "Book"
        if item.page and item.page > 1 then title = title .. ", page " .. item.page end
        return "Narrator", title
    end
    local title = item.title
    if not title and item.quest then title = "Quest " .. item.quest end
    if item.kind == "complete" then title = (title or "") .. " (turn-in)" end
    return item.speaker or "Narrator", title or ""
end

local shownItem, idleSince
local elapsed = 0

local function Redraw()
    local item, handle = KN.Current()
    if not item then return end
    local playing, pos, dur = nil, 0, nil
    if handle then playing, pos, dur = KeldurnVoiceState(handle) end
    pos = tonumber(pos) or 0
    dur = tonumber(dur) or item.dur or 0
    if dur > 0 then bar:SetValue(math.min(pos / dur, 1)) else bar:SetValue(0) end
    timeText:SetText(Clock(pos) .. " / " .. Clock(dur))
    local n = KN.QueueLength()
    queueText:SetText(n > 0 and ("+" .. n) or "")
    Buttons()
    if KN.db.head.subs then
        subText:SetText(CueAt(item, pos) or "")
    else
        subText:SetText("")
    end
end

local function Place()
    local h = KN.db.head
    head:ClearAllPoints()
    head:SetPoint(h.point, UIParent, h.relPoint, h.x, h.y)
    head:SetScale(h.scale)
end

-- Player.lua calls this whenever the playing line changes (a start, a stop, the end of the queue).
function KN.OnLineChanged()
    -- Core's ADDON_LOADED (the /reload restore) can call this before ours set up db.head.
    if not (KN.db and KN.db.head) then return end
    local item = KN.Current()
    if item then
        idleSince = nil
        if item ~= shownItem then
            shownItem = item
            local name, title = Describe(item)
            nameText:SetText(name)
            titleText:SetText(title)
            ShowSpeaker(item)
        end
        if KN.db.head.shown then
            head:SetAlpha(1)
            head:Show()
        end
        Redraw()
    elseif head:IsShown() then
        idleSince = GetTime()
    end
end

head:SetScript("OnUpdate", function()
    elapsed = elapsed + arg1
    if elapsed < TICK then return end
    elapsed = 0
    if idleSince then
        local t = GetTime() - idleSince
        if t >= LINGER then
            idleSince, shownItem = nil, nil
            head:Hide()
        else
            head:SetAlpha(1 - t / LINGER)
        end
        return
    end
    Redraw()
end)

head:SetScript("OnDragStart", function()
    if not KN.db.head.locked then this:StartMoving() end
end)
head:SetScript("OnDragStop", function()
    this:StopMovingOrSizing()
    local point, _, relPoint, x, y = this:GetPoint()
    local h = KN.db.head
    h.point, h.relPoint, h.x, h.y = point, relPoint, x, y
end)

-- Hover: who speaks with which voice, and what waits in the queue.
head:SetScript("OnEnter", function()
    local item = KN.Current()
    if not item then return end
    GameTooltip:SetOwner(this, "ANCHOR_TOP")
    local name, title = Describe(item)
    GameTooltip:AddLine(name)
    if title ~= "" then GameTooltip:AddLine(title, 1, 1, 1) end
    if item.entry and item.entry.v then GameTooltip:AddLine("voice: " .. item.entry.v, 0.7, 0.7, 0.7) end
    local q = KN.Queue()
    if table.getn(q) > 0 then
        GameTooltip:AddLine("Next:", 1, 0.82, 0)
        for i = 1, table.getn(q) do
            local _, t = Describe(q[i])
            GameTooltip:AddLine(i .. ". " .. t, 0.9, 0.9, 0.9)
        end
    end
    GameTooltip:AddLine("Drag to move; /kn lock, /kn scale, /kn subs", 0.5, 0.5, 0.5)
    GameTooltip:Show()
end)
head:SetScript("OnLeave", function() GameTooltip:Hide() end)

-- /kn head | lock | scale <0.5-2> | subs | reset
function KN.HeadCommand(cmd, rest)
    local h = KN.db.head
    if cmd == "head" then
        h.shown = not h.shown
        if not h.shown then head:Hide() elseif KN.Current() then KN.OnLineChanged() end
        KN.Print("window " .. (h.shown and "on" or "off"))
    elseif cmd == "lock" then
        h.locked = not h.locked
        KN.Print("window " .. (h.locked and "locked" or "unlocked"))
    elseif cmd == "scale" then
        local v = tonumber(rest)
        if v and v >= 0.5 and v <= 2 then
            h.scale = v
            Place()
        end
        KN.Print("window scale " .. h.scale)
    elseif cmd == "subs" then
        h.subs = not h.subs
        KN.Print("subtitles " .. (h.subs and "on" or "off"))
    elseif cmd == "reset" then
        for k, v in pairs(HEAD_DEFAULTS) do
            if k ~= "shown" and k ~= "subs" then h[k] = v end
        end
        Place()
        KN.Print("window position reset")
    end
end

local events = CreateFrame("Frame")
events:RegisterEvent("ADDON_LOADED")
events:SetScript("OnEvent", function()
    if arg1 ~= "KeldurnNarrator" then return end
    if type(KN.db.head) ~= "table" then KN.db.head = {} end
    for k, v in pairs(HEAD_DEFAULTS) do
        if KN.db.head[k] == nil then KN.db.head[k] = v end
    end
    -- 0.3: the default scale went from 1 to 0.8; a window still at the old default follows it.
    if not KN.db.head.layout then
        if KN.db.head.scale == 1 then KN.db.head.scale = HEAD_DEFAULTS.scale end
        KN.db.head.layout = 2
    end
    Place()
    if KN.Current() then KN.OnLineChanged() end
end)
