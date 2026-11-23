-- "Listen" in the quest log: reads the selected quest's text again, by KeldurnGetQuestLogID.
-- It sits left of the quest count box (QuestLogCountLeft, stock QuestLogFrame.xml): the bottom
-- row is full (Abandon, Share, Exit).
local KN = KeldurnNarrator

if not (QuestLogFrame and KeldurnGetQuestLogID) then return end

local function SelectedQuest()
    local index = GetQuestLogSelection and GetQuestLogSelection()
    if not index or index < 1 then return nil end
    local id = KeldurnGetQuestLogID(index)
    local title = GetQuestLogTitle(index)
    return id, title
end

local button = CreateFrame("Button", "KeldurnNarratorQuestLogButton", QuestLogFrame, "UIPanelButtonTemplate")
button:SetWidth(70)
button:SetHeight(20)
if QuestLogCountLeft then
    button:SetPoint("RIGHT", QuestLogCountLeft, "LEFT", -8, 0)
else
    button:SetPoint("TOPRIGHT", QuestLogFrame, "TOPRIGHT", -170, -41)
end
button:SetText("Listen")

button:SetScript("OnClick", function()
    local id, title = SelectedQuest()
    local item = id and KN.QuestItem(id, "detail")
    if not item then
        KN.Print("no voice for this quest")
        return
    end
    item.title = title
    KN.PlayNow(item)
end)

button:SetScript("OnEnter", function()
    GameTooltip:SetOwner(this, "ANCHOR_RIGHT")
    GameTooltip:AddLine("KeldurnNarrator")
    GameTooltip:AddLine("Read the selected quest aloud", 1, 1, 1)
    GameTooltip:Show()
end)
button:SetScript("OnLeave", function() GameTooltip:Hide() end)

-- Enabled only when the pack has the selected quest; the selection has no event of its own,
-- so look a few times a second while the log is open.
local elapsed = 0
button:SetScript("OnUpdate", function()
    elapsed = elapsed + arg1
    if elapsed < 0.3 then return end
    elapsed = 0
    local id = SelectedQuest()
    if id and KN.HasVoice and KN.QuestItem(id, "detail") then
        this:Enable()
    else
        this:Disable()
    end
end)
