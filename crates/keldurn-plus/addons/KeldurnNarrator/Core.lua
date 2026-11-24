-- KeldurnNarrator: Russian voice-over from the CatQuest voice packs (CatQuest_Voices, CatQuest_Books),
-- played through the Keldurn voice channel (KeldurnPlayVoice / KeldurnStopVoice / KeldurnVoiceState /
-- KeldurnSetVoiceVolume) and GetQuestID. Lua 5.0: no `...` in expressions, no `#`, no `%`, no string methods.
-- The voice packs are CatQuest's (https://www.curseforge.com/wow/addons/catquest), CC BY-NC-SA 4.0; see NOTICE.

KeldurnNarrator = KeldurnNarrator or {}
local KN = KeldurnNarrator
-- The tables the installer generates into Data/ from the CatQuest core (BookAliasEN, AreaRu, LoreZones).
KeldurnNarratorData = KeldurnNarratorData or {}

KN.VERSION = "0.4.0"
KN.QUEST_DIR = "Interface\\AddOns\\CatQuest_Voices\\Sounds\\q\\"
KN.BOOK_DIR = "Interface\\AddOns\\CatQuest_Books\\Sounds\\b\\"

-- The client gives the voice channel and GetQuestID only on the Keldurn Plus build.
KN.HasVoice = KeldurnPlayVoice ~= nil and KeldurnStopVoice ~= nil and KeldurnVoiceState ~= nil
KN.HasQuestID = GetQuestID ~= nil

local DEFAULTS = {
    volume = 1.0,   -- 0..1, KeldurnSetVoiceVolume
    quests = true,  -- read the quest text when the quest panel opens
    turnin = true,  -- read the reward text when the reward panel opens
    books = true,   -- read book, letter and plaque pages
    debug = false,  -- say in chat what plays and what has no voice
}

-- Chat output stays ASCII: pfUI's chat font is drawn without Cyrillic on this client.
function KN.Print(msg)
    DEFAULT_CHAT_FRAME:AddMessage("|cffd8b56cNarrator:|r " .. tostring(msg))
end

function KN.Debug(msg)
    if KN.db and KN.db.debug then KN.Print(msg) end
end

-- The pack's variant for the player's sex: key into the subtitles (c) and the file suffix.
-- Only an entry with g = 1 has _m/_f files; the others have one file for everybody (key x).
function KN.SexKey(entry)
    if not entry.g then return "x", "" end
    if UnitSex("player") == 3 then return "f", "_f" end
    return "m", "_m"
end

-- The line's length in seconds: the exact one for this variant when the pack gives it, else d.
function KN.Duration(entry, key)
    if type(entry.ds) == "table" and tonumber(entry.ds[key]) then return tonumber(entry.ds[key]) end
    return tonumber(entry.d)
end

function KN.CountKeys(t)
    local n = 0
    if type(t) == "table" then
        for _ in pairs(t) do n = n + 1 end
    end
    return n
end

local function ApplyDefaults(db)
    for k, v in pairs(DEFAULTS) do
        if db[k] == nil then db[k] = v end
    end
end

function KN.SetVolume(v)
    v = tonumber(v) or 1
    if v < 0 then v = 0 elseif v > 1 then v = 1 end
    KN.db.volume = v
    if KeldurnSetVoiceVolume then KeldurnSetVoiceVolume(v) end
end

local function Help()
    KN.Print("KeldurnNarrator (" .. KN.VERSION .. ") commands:")
    KN.Print("/kn stop - stop and clear the queue;  /kn pause - pause / resume;  /kn next - skip to the next line;  /kn replay - play the last line again")
    KN.Print("/kn vol 0-100 - voice volume (now " .. math.floor(KN.db.volume * 100 + 0.5) .. ");  /kn q <questID> [t] - play a quest (t = turn-in)")
    KN.Print("/kn quests | /kn turnin | /kn books - toggle reading quests / turn-ins / books;  /kn debug - toggle chat diagnostics;  /kn status")
    KN.Print("/kn head - window on/off;  /kn subs - subtitles on/off;  /kn lock - lock the window;  /kn scale 0.5-2;  /kn reset - window position")
end

local function Status()
    local pack = CatQuestVoicePack
    KN.Print("KeldurnNarrator (" .. KN.VERSION .. ")"
        .. ", voice channel " .. (KN.HasVoice and "yes" or "NO (needs the Keldurn Plus client)")
        .. ", GetQuestID " .. (KN.HasQuestID and "yes" or "NO"))
    KN.Print("quests pack: " .. (pack and pack.quests and (KN.CountKeys(pack.quests) .. " quests") or "not loaded (CatQuest_Voices)")
        .. "; books pack: " .. (pack and pack.books and (KN.CountKeys(pack.books) .. " pages") or "not loaded (CatQuest_Books)")
        .. "; English page table: " .. (KeldurnNarratorData.BookAliasEN and (KN.CountKeys(KeldurnNarratorData.BookAliasEN) .. " keys") or "missing (run the installer)"))
    KN.Print("reading: quests " .. (KN.db.quests and "on" or "off") .. ", turn-ins " .. (KN.db.turnin and "on" or "off") .. ", books " .. (KN.db.books and "on" or "off")
        .. ", volume " .. math.floor(KN.db.volume * 100 + 0.5) .. ", debug " .. (KN.db.debug and "on" or "off")
        .. ", queue " .. KN.QueueLength())
    -- The whole UI's Lua memory against its cap (scriptMemory, KB): the pack indexes take ~24 MB.
    local used = gcinfo()
    -- GetCVar raises on a CVar the client lacks, as 1.12's does
    local ok, value = pcall(GetCVar, "scriptMemory")
    local cap = ok and tonumber(value) or nil
    KN.Print("UI memory: " .. math.floor(used / 1024 + 0.5) .. " MB"
        .. (cap and cap > 0 and (" of " .. math.floor(cap / 1024 + 0.5) .. " MB allowed") or ""))
end

local function Toggle(field, label)
    KN.db[field] = not KN.db[field]
    KN.Print(label .. " " .. (KN.db[field] and "on" or "off"))
end

SLASH_KELDURNNARRATOR1 = "/kn"
SLASH_KELDURNNARRATOR2 = "/narrator"
SlashCmdList["KELDURNNARRATOR"] = function(msg)
    local _, _, cmd, rest = string.find(msg or "", "^%s*(%S*)%s*(.-)%s*$")
    cmd = string.lower(cmd or "")
    if cmd == "stop" then
        KN.Stop(true)
    elseif cmd == "pause" then
        KN.TogglePause()
    elseif cmd == "next" then
        KN.Next()
    elseif cmd == "replay" then
        KN.Replay()
    elseif cmd == "vol" or cmd == "volume" then
        local n = tonumber(rest)
        if n then KN.SetVolume(n / 100) end
        KN.Print("volume " .. math.floor(KN.db.volume * 100 + 0.5))
    elseif cmd == "q" then
        local _, _, id, t = string.find(rest or "", "^(%d+)%s*(%a*)")
        if not KN.PlayQuest(tonumber(id), t == "t" and "complete" or "detail") then
            KN.Print("no voice for quest " .. tostring(id))
        end
    elseif cmd == "quests" then
        Toggle("quests", "reading quests")
    elseif cmd == "turnin" then
        Toggle("turnin", "reading turn-ins")
    elseif cmd == "books" then
        Toggle("books", "reading books")
    elseif cmd == "debug" then
        Toggle("debug", "debug")
    elseif (cmd == "head" or cmd == "lock" or cmd == "scale" or cmd == "subs" or cmd == "reset") and KN.HeadCommand then
        KN.HeadCommand(cmd, rest)
    elseif cmd == "status" then
        Status()
    else
        Help()
    end
end

local events = CreateFrame("Frame")
events:RegisterEvent("ADDON_LOADED")
events:RegisterEvent("PLAYER_LOGIN")
events:SetScript("OnEvent", function()
    if event == "ADDON_LOADED" and arg1 == "KeldurnNarrator" then
        KeldurnNarratorDB = KeldurnNarratorDB or {}
        KN.db = KeldurnNarratorDB
        ApplyDefaults(KN.db)
        KN.SetVolume(KN.db.volume)
        KN.Restore()
    elseif event == "PLAYER_LOGIN" then
        if not KN.HasVoice then
            KN.Print("this client has no voice channel - voice-over is off.")
        elseif not (CatQuestVoicePack and CatQuestVoicePack.quests) then
            KN.Print("the CatQuest_Voices pack is not loaded - quests stay silent.")
        end
    end
end)
