-- Books, letters, plaques: each page the reader shows (ITEM_TEXT_READY) is read by the narrator, or
-- by the letter's author, from the CatQuest_Books pack (Sounds\b\<key>[_m|_f].ogg), the page found by
-- its English text (BookMatch.lua). A page cuts in: it replaces the page before it, and a quest
-- line it interrupts plays again after it. Closing the reader stops its pages (ITEM_TEXT_CLOSED).
local KN = KeldurnNarrator

function KN.BookItem(key, title, page)
    local books = CatQuestVoicePack and CatQuestVoicePack.books
    local entry = books and key and books[key]
    if type(entry) ~= "table" then return nil end
    local sex, suffix = KN.SexKey(entry)
    return {
        path = KN.BOOK_DIR .. key .. suffix .. ".ogg",
        key = sex,
        entry = entry,
        dur = KN.Duration(entry, sex),
        kind = "book",
        book = key,
        title = title,
        page = page,
    }
end

local function OnPage()
    local text = ItemTextGetText and ItemTextGetText()
    local key = KN.FindBook(text, UnitName("player"))
    if not key then
        KN.Debug("no voice for this page")
        return
    end
    local item = KN.BookItem(key, ItemTextGetItem and ItemTextGetItem(), ItemTextGetPage and ItemTextGetPage())
    if item then KN.PlayInterrupting(item) end
end

local events = CreateFrame("Frame")
events:RegisterEvent("ITEM_TEXT_READY")
events:RegisterEvent("ITEM_TEXT_CLOSED")
events:SetScript("OnEvent", function()
    if not (KN.db and KN.db.books) then return end
    if event == "ITEM_TEXT_READY" then
        OnPage()
    elseif event == "ITEM_TEXT_CLOSED" then
        KN.DropKind("book")
    end
end)
