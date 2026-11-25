-- "Listen" in the quest log: reads the selected quest's text again, by KeldurnGetQuestLogID.
-- It is the book portrait in the log's top-left corner (UI-QuestLog-BookIcon, 64x64 at 4,-4 in
-- stock QuestLogFrame.xml), made clickable: a round glow on hover and a small play arrow while the
-- selected quest has a voice. The top row is taken (Track, the quest count) and so is the bottom.
-- pfUI's "Quest Log" skin strips the portrait and lays the window out anew; there the button
-- becomes a small pfUI arrow button in the free top-left corner, beside the title row.
local KN = KeldurnNarrator

if not (QuestLogFrame and KeldurnGetQuestLogID) then return end

local function SelectedQuest()
    local index = GetQuestLogSelection and GetQuestLogSelection()
    if not index or index < 1 then return nil end
    local id = KeldurnGetQuestLogID(index)
    local title = GetQuestLogTitle(index)
    return id, title
end

local button = CreateFrame("Button", "KeldurnNarratorQuestLogButton", QuestLogFrame)
button:SetWidth(56)
button:SetHeight(56)
button:SetPoint("CENTER", QuestLogFrame, "TOPLEFT", 36, -36)
button:SetHighlightTexture("Interface\\Minimap\\UI-Minimap-ZoomButton-Highlight")

local arrow = button:CreateTexture(nil, "OVERLAY")
arrow:SetWidth(26)
arrow:SetHeight(26)
arrow:SetPoint("BOTTOMRIGHT", button, "BOTTOMRIGHT", 6, -6)
arrow:SetTexture("Interface\\Buttons\\UI-SpellbookIcon-NextPage-Up")
button.arrow = arrow

button:SetScript("OnMouseDown", function() if this:IsEnabled() then arrow:SetTexture("Interface\\Buttons\\UI-SpellbookIcon-NextPage-Down") end end)
button:SetScript("OnMouseUp", function() arrow:SetTexture("Interface\\Buttons\\UI-SpellbookIcon-NextPage-Up") end)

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
    if this:IsEnabled() then
        GameTooltip:AddLine("Click: read the selected quest aloud", 1, 1, 1)
    else
        GameTooltip:AddLine("The selected quest has no voice-over", 0.7, 0.7, 0.7)
    end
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
        if not this.pfui then arrow:Show() end
    else
        this:Disable()
        arrow:Hide()
    end
end)

-- pfUI: its skin runs on pfUI's ADDON_LOADED, which comes after ours (addons load by name), so
-- look once at login. A skin the player turned off in /pfui leaves the stock look.
local function PfuiSkinsQuestLog()
    return pfUI and pfUI.skin and pfUI.skin["Quest Log"] and pfUI.api and pfUI.api.SkinArrowButton
        and not (pfUI_config and pfUI_config.disabled and pfUI_config.disabled["skin_Quest Log"] == "1")
end

local login = CreateFrame("Frame")
login:RegisterEvent("PLAYER_LOGIN")
login:SetScript("OnEvent", function()
    login:UnregisterEvent("PLAYER_LOGIN")
    if not PfuiSkinsQuestLog() then return end
    button.pfui = true
    arrow:Hide()
    pfUI.api.SkinArrowButton(button, "right", 18)
    button:ClearAllPoints()
    button:SetPoint("TOPLEFT", QuestLogFrame, "TOPLEFT", 10, -8)
end)
