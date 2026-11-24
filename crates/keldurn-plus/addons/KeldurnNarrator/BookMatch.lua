-- Which pack page an English book page is: the page's Latin letters and digits, lowercased, hashed,
-- looked up in KeldurnNarratorData.BookAliasEN (generated from CatQuest's BooksEN.lua), whose value
-- is the pack page's key in CatQuestVoicePack.books (or a list: the current one, then fallbacks).
-- Ported from CatQuest (TextMatch.lua FindBookEN, Core.lua TextHash; MIT, see NOTICE) to Lua 5.0.
-- Pure functions, no frames: they run outside the game too.
local KN = KeldurnNarrator

local TWO32 = 4294967296
local EN_MIN = 12  -- shorter keys are too common to name one page (CatQuest's MIN_KEY)

-- CatQuest's hash: h = (h * 31 + byte) mod 2^32 over the bytes, as 8 hex digits. h * 31 + 255 stays
-- below 2^37, exact in a double; the hex is two 16-bit halves so no %x sees a value past 2^31.
function KN.TextHash(s)
    local h = 0
    for i = 1, string.len(s) do
        h = math.mod(h * 31 + string.byte(s, i), TWO32)
    end
    return string.format("%04x%04x", math.floor(h / 65536), math.mod(h, 65536))
end

-- The key text: Latin letters and digits only, lowercased (line breaks and punctuation differ
-- between clients and emulator databases; the letters do not).
function KN.EnLetters(s)
    local lower = string.lower(s)
    return (string.gsub(lower, "[^0-9a-z]", ""))
end

local function IsWordByte(b)
    return b ~= nil and ((b >= 48 and b <= 57) or (b >= 65 and b <= 90) or (b >= 97 and b <= 122) or b >= 128)
end

-- `name` dropped where it stands as a whole word (not inside "needed" for a player named Ed).
function KN.DropName(s, name)
    if type(name) ~= "string" or name == "" then return s end
    local out, init = "", 1
    while true do
        local a, b = string.find(s, name, init, true)
        if not a then break end
        local before = a > 1 and string.byte(s, a - 1) or nil
        local after = string.byte(s, b + 1)
        if IsWordByte(before) or IsWordByte(after) then
            out = out .. string.sub(s, init, b)
        else
            out = out .. string.sub(s, init, a - 1) .. " "
        end
        init = b + 1
    end
    return out .. string.sub(s, init)
end

local function AliasHit(v, books)
    if type(v) == "string" then
        if books[v] then return v end
    elseif type(v) == "table" then
        for i = 1, table.getn(v) do
            if books[v[i]] then return v[i] end
        end
    end
    return nil
end

local cache = {}

-- The pack page key for an English page's text, or nil. The game puts the player's name in for
-- $N, which the table was built without: try without the name (as written and in capitals, then
-- lowercased too), then the text as it is (a name that is also a word of the page).
function KN.FindBook(text, playerName)
    local alias = KeldurnNarratorData and KeldurnNarratorData.BookAliasEN
    local books = CatQuestVoicePack and CatQuestVoicePack.books
    if not (alias and books) or type(text) ~= "string" or text == "" then return nil end
    local hit = cache[text]
    if hit ~= nil then return hit or nil end
    local tries = {}
    if type(playerName) == "string" and playerName ~= "" then
        -- UTF-8 punctuation (no-break space, dashes, quotes) reads as a word boundary
        local s = string.gsub(text, "\194[\128-\191]", " ")
        s = string.gsub(s, "\226[\128-\191][\128-\191]", " ")
        s = KN.DropName(KN.DropName(s, playerName), string.upper(playerName))
        table.insert(tries, s)
        table.insert(tries, KN.DropName(s, string.lower(playerName)))
    end
    table.insert(tries, text)
    hit = false
    local done = {}
    for i = 1, table.getn(tries) do
        local key = KN.EnLetters(tries[i])
        if string.len(key) >= EN_MIN and not done[key] then
            done[key] = true
            local h = AliasHit(alias[KN.TextHash(key)], books)
            if h then
                hit = h
                break
            end
        end
    end
    cache[text] = hit
    return hit or nil
end
