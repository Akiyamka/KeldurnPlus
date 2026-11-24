-- The queue: one line plays at a time, the rest wait in order; the same file is never queued twice.
-- An item: { path = file to play, key = x|m|f (subtitles), entry = pack record, dur = seconds,
--            quest = id, kind = detail|complete, title = text }
local KN = KeldurnNarrator

local queue = {}
local current, handle, last
local paused = false

local POLL = 0.25  -- seconds between KeldurnVoiceState reads

local function Same(a, b)
    return a ~= nil and b ~= nil and a.path == b.path
end

-- The playing line survives /reload in the client; keep its handle and item in the saved variables
-- so the reloaded addon still knows it (and can stop it) instead of talking over it.
local function Remember()
    if not KN.db then return end
    if handle then
        -- without the pack record (entry): it is the pack's, and holds every subtitle
        local item = {}
        for k, v in pairs(current) do
            if k ~= "entry" then item[k] = v end
        end
        KN.db.playing = { handle = handle, item = item }
    else
        KN.db.playing = nil
    end
end

local function Describe(item)
    local what = item.kind == "complete" and "turn-in" or (item.kind or "line")
    return what .. " " .. tostring(item.quest or "") .. " (" .. string.format("%.0f", item.dur or 0) .. " s)"
end

local function StartNext()
    current, handle, paused = nil, nil, false
    while table.getn(queue) > 0 do
        local item = table.remove(queue, 1)
        local h = KeldurnPlayVoice(item.path)
        if h then
            current, handle, last = item, h, item
            KN.Debug("playing " .. Describe(item))
            break
        end
        KN.Debug("no file " .. item.path)
    end
    Remember()
    if KN.OnLineChanged then KN.OnLineChanged() end
end

-- The line playing now and its handle, nil when idle.
function KN.Current()
    return current, handle
end

-- The waiting lines, first to play first (read only).
function KN.Queue()
    return queue
end

function KN.QueueLength()
    return table.getn(queue)
end

function KN.IsQueued(item)
    if Same(current, item) then return true end
    for i = 1, table.getn(queue) do
        if Same(queue[i], item) then return true end
    end
    return false
end

-- Put a line at the end of the queue; it starts at once when nothing plays.
function KN.Enqueue(item)
    if not KN.HasVoice or not item or KN.IsQueued(item) then return false end
    table.insert(queue, item)
    if not handle then StartNext() end
    return true
end

-- A line that cuts in (a book page): it replaces a line of its own kind, and a line of another
-- kind it interrupts (a quest) goes back to the head of the queue, to play again after it.
function KN.PlayInterrupting(item)
    if not KN.HasVoice or not item or Same(current, item) then return false end
    local resume = current
    if resume and resume.kind == item.kind then resume = nil end
    if handle then KeldurnStopVoice(handle, 150) end
    if resume then table.insert(queue, 1, resume) end
    table.insert(queue, 1, item)
    StartNext()
    return true
end

-- Drop every line of `kind` (the reader closed: its pages), playing or waiting.
function KN.DropKind(kind)
    for i = table.getn(queue), 1, -1 do
        if queue[i].kind == kind then table.remove(queue, i) end
    end
    if current and current.kind == kind then
        KN.Next()
    elseif KN.OnLineChanged then
        KN.OnLineChanged()
    end
end

-- Play a line now, cutting the current one short; the queue waits behind it.
function KN.PlayNow(item)
    if not KN.HasVoice or not item then return false end
    if handle then KeldurnStopVoice(handle, 150) end
    table.insert(queue, 1, item)
    StartNext()
    return true
end

function KN.Stop(clear)
    if handle then KeldurnStopVoice(handle, 150) end
    current, handle, paused = nil, nil, false
    if clear then queue = {} end
    Remember()
    if KN.OnLineChanged then KN.OnLineChanged() end
end

-- Pause holds the line where it is (the client keeps its position); resume goes on from there.
-- Needs KeldurnPauseVoice/KeldurnResumeVoice, which older client builds lack.
function KN.CanPause()
    return KeldurnPauseVoice ~= nil and KeldurnResumeVoice ~= nil
end

function KN.IsPaused()
    return paused
end

function KN.TogglePause()
    if not (handle and KN.CanPause()) then return end
    if paused then
        KeldurnResumeVoice(handle, 120)
    else
        KeldurnPauseVoice(handle, 120)
    end
    paused = not paused
    if KN.OnLineChanged then KN.OnLineChanged() end
end

function KN.Next()
    KN.Stop(false)
    StartNext()
end

function KN.Replay()
    if last then KN.PlayNow(last) end
end

-- After /reload: pick the line the previous session left playing back up, if it still plays.
function KN.Restore()
    local p = KN.db and KN.db.playing
    KN.db.playing = nil
    if not (KN.HasVoice and type(p) == "table" and p.handle) then return end
    local playing, _, _, held = KeldurnVoiceState(p.handle)
    if playing then
        current, handle, last = p.item, p.handle, p.item
        paused = held and true or false
        -- the pack record (subtitles) was not saved; look it up again
        local fresh
        if current.book and KN.BookItem then
            fresh = KN.BookItem(current.book)
        elseif current.quest and KN.QuestItem then
            fresh = KN.QuestItem(current.quest, current.kind)
        end
        if fresh then current.entry = fresh.entry end
        Remember()
        if KN.OnLineChanged then KN.OnLineChanged() end
    end
end

-- The end of a line: KeldurnVoiceState answers nil once it has played out (or failed, or the client
-- has no audio device), and the next line starts.
local poll = CreateFrame("Frame")
local elapsed = 0
poll:SetScript("OnUpdate", function()
    elapsed = elapsed + arg1
    if elapsed < POLL then return end
    elapsed = 0
    if handle and not KeldurnVoiceState(handle) then
        StartNext()
    end
end)
