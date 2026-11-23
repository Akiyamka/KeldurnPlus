-- Quests: the quest panel's text in the giver's voice (QUEST_DETAIL), the reward text in the voice of
-- whoever takes the quest in (QUEST_COMPLETE). The pack keys quests by their id:
--   CatQuestVoicePack.quests[id] = { d, v, g, ds, c, t = { ...turn-in... }, npc = { [npcID] = variant } }
--   files CatQuest_Voices\Sounds\q\<id>[_t][_m|_f].ogg
-- Per-NPC variants (_n<npcID>, 86 quests) need the NPC's creature id, which the client does not give
-- yet; the main recording plays instead.
local KN = KeldurnNarrator

function KN.QuestItem(id, kind)
    local pack = CatQuestVoicePack and CatQuestVoicePack.quests
    local entry = pack and id and pack[id]
    if not entry then return nil end
    local file = tostring(id)
    if kind == "complete" then
        entry = entry.t
        file = file .. "_t"
    elseif not entry.d then
        return nil  -- the pack has only the turn-in of this quest
    end
    if type(entry) ~= "table" then return nil end
    local key, suffix = KN.SexKey(entry)
    return {
        path = KN.QUEST_DIR .. file .. suffix .. ".ogg",
        key = key,
        entry = entry,
        dur = KN.Duration(entry, key),
        quest = id,
        kind = kind,
    }
end

-- /kn q <id> [t]: a quest's line without its NPC, for checks; cuts the current line short.
function KN.PlayQuest(id, kind)
    local item = KN.QuestItem(id, kind)
    if not item then return false end
    return KN.PlayNow(item)
end

local function OnPanel(kind)
    local id = GetQuestID and GetQuestID()
    if not id then
        KN.Debug("the quest panel has no quest id")
        return
    end
    local item = KN.QuestItem(id, kind)
    if not item then
        KN.Debug("no voice for quest " .. id .. (kind == "complete" and " (turn-in)" or ""))
        return
    end
    item.title = GetTitleText and GetTitleText()
    -- Who speaks: the portrait finds this unit again by name when the line starts (it may wait
    -- in the queue while the player walks away).
    item.speaker = UnitName("npc")
    KN.Enqueue(item)
end

local events = CreateFrame("Frame")
events:RegisterEvent("QUEST_DETAIL")
events:RegisterEvent("QUEST_COMPLETE")
events:SetScript("OnEvent", function()
    if not KN.db then return end
    if event == "QUEST_DETAIL" then
        if KN.db.quests then OnPanel("detail") end
    elseif event == "QUEST_COMPLETE" then
        if KN.db.turnin then OnPanel("complete") end
    end
end)
