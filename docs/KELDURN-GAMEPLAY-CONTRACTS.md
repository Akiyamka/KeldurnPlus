# Keldurn desktop gameplay extensions

This contract describes the installed **native build 10**, not a live account capture.
The image is `/path/to/workspace/Keldurn/KeldurnData/app/10/KeldurnGame.exe`,
108835328 bytes, SHA-256
`526525a1fda42740eec81d0854f3a4eb45e6e95e8663aa016b4110d3205821bd`.
Addresses below are virtual addresses with image base `0x140000000`.

Evidence levels: **native** means instructions or embedded desktop UI; **later port**
means the separately installed original-client Lua port, which can differ from build 10;
**policy** is our explicit implementation choice where the native consumer remains unknown.
No original interface files or executable bytes are added to this repository.

## Shared transport and ownership

Both directions use `MSG_LOOKING_FOR_GROUP`, opcode `0x1ff`. The body is
`KLDN | version:u8=1 | channel:u8 | kind:u8 | payload`; integers below are little endian.
Recognition of `KLDN` must precede stock LFG parsing. A short, unknown-version/channel/kind
extension remains opaque and handled; it must never become a stock LFG result or a dropped
packet streak. The generic encoder's bound is the existing 23-bit world frame minus its
four-byte client opcode and seven-byte envelope, not an invented server gameplay bound.

The shared interface is `SessionEvent::KeldurnExtension(messages::KeldurnExtension)` and
`ClientCommand::KeldurnExtension { channel, kind, payload }`. Independent channel handlers
filter `extension.envelope()`; the handler registry runs **all** handlers for a kind, in
registration order (`net/handlers.rs`, `NetHandlers::run`). Typed codecs belong in
`messages/keldurn/{dungeons,quests}.rs`; session resources and Lua bindings belong to their
respective app/UI feature modules. One `WorldWriter::keldurn_extension` frames outgoing
intents. No feature should introduce a second raw socket or second generic dispatcher.

Enable extension handshakes only in the launcher's explicit Keldurn profile
(`KELDURN_EXTENSIONS=1`). Ordinary Everwood and offline sessions send none. Reset per-character
state on logout, disconnect and character change; send a fresh hello on each world connection,
not every zone transition. These are session policy boundaries; the network does not prove
server support merely by accepting a TCP connection. User actions wait for valid capability
or channel state, and a malformed update must not partially replace that state.

## Admission flags and hello

**Native:** `/api/play`'s `keldurn_dungeons_client_enable` is a **JSON string**, enabled only
by the exact string `"1"`. It is not the JSON boolean `true`.
The field-key comparison is `0x144287f1e..0x144287f35`; its value is deserialized by
`0x144288476 -> 0x144272060`, whose string parser requires a quote at `0x1442720d5`.
Missing field handling `0x144288ad5..0x144288aeb` supplies an empty string. Final admission
conversion checks string length 1 and byte `0x31` at `0x14428996a..0x14428997f` and stores
the boolean at admission `+0x61` (`0x1442899da`). This selects extended dungeon support;
it does **not** disable the legacy finder. Treat other values as the legacy mode in our
retained metadata consumer; do not make a fixture's fabricated boolean a contract.

Channel 1 hello is kind 1, payload `02` for extended dungeon support
(`0x14170f480`), or legacy payload `01` (`0x14170fa60`). Both branches share the native
producer `0x140ae00fc..0x140ae0123`: it doubles the extended boolean and adds `0x93`,
then enqueues the command. Dispatcher table `0x1458433e8` maps tag `0x93` to
`0x140696df5 -> 0x14170fa60`, and `0x95` to `0x14069639c -> 0x14170f480`.
The boolean's lazy getter is `0x140ae3460`; it stores the one-byte flag at `0x14637527c`.
In our fork the explicit Keldurn launcher profile enables negotiation, offline disables it,
and admission selects which of these two hellos to send.

Native negotiation resets its attempt byte to zero and last-send time to negative infinity
at `0x140adffc2..0x140adffd4`, so the first attempt is immediate. While the server catalog
is unavailable, `0x140ae00be..0x140ae0144` permits at most three total attempts with at least
15 seconds between attempts (`f64` constant `0x144ed2208`). It increments the counter after
enqueueing, including a returned enqueue error. Identity/resource-generation changes reset
that schedule (`0x140adfedf..0x140ae004d`). Our session connect/end events reset the schedule;
accepted catalog 101 stops it, including an empty catalog. The native catalog event branch
`0x14116065d` sets the availability byte before replacing its catalog vector; the app mirror
copies that byte into Lua model `+0x1580` (`0x140ae044d`, `0x140ae05aa`, `0x140ae19cb`).

Channel 3 hello is kind 1, payload the ten ASCII
bytes `questlog40`: exactly `KLDN\x01\x03\x01questlog40` (17 bytes).
Its serializer is `0x144d426f0..0x144d427d6`; `0x144d42a00` sends it on opcode `0x1ff`;
the world-socket path calls it at `0x1406a4890`. No separate quest-log admission toggle was
found. Channel 3 negotiation does not depend on receiving the LFG catalog.

The native quest hello is **after `CMSG_PLAYER_LOGIN`** and its login prelude.
In `0x14069f1f0` the successful path sends opcode `0x3d` at `0x1406a0233`, branches via
`0x1406a0289` to `0x14069face`, sends active mover `0x26a` at `0x14069fb05`, and enters
the account-data prelude via `0x14069fc6a`. The native opcode dispatcher constructs tutorial
`0xfd` at `0x1416df50c..0x1416df56d` and account-data digests `0x209` at
`0x1416e21f2..0x1416e2316`. The prelude recognizes these and account-data updates `0x20c`
(`0x1406a34d1..0x1406a34e5`). Its completion guard `0x1406a4092..0x1406a40ee` requires
both tutorial and digest observations, with all eight pending-import bytes cleared.
It then reaches `0x1406a522b..0x1406a52bf`, `0x1406a474e..0x1406a4839`, and the single
quest hello at `0x1406a4890`. World verification `0x236` is handled by the generic buffering
path (`0x1416e25a5`, `0x1406a3742..0x1406a381e`); it is not an additional readiness gate.

Our IO publishes `SessionEvent::Connected` before subsequent world events in FIFO order.
Finder negotiation starts there and follows the bounded immediate/15-second schedule above.
Quest ownership also starts there, seeding tutorial readiness from any cached tutorial bank,
but its one hello waits for both prelude observations. A valid digest received during
authentication or character selection is cached only as a boolean. IO consumes that flag for
one entry and emits the payload-free `AccountDataMd5Observed` immediately after Connected;
rejoining a session clears the cached flag. An ordinary streamed digest supplies the same
readiness signal. Neither path replays cached settings payloads. Our local-only settings
perform no imports or uploads, so there are no pending imports to await; readiness uses
neither a fixed sleep nor a world-verification gate.

## Channel 3: twenty extra quest slots

**Native:** `0x141705060..0x141705260` accepts exactly these server layouts. Offsets in
this table include the seven-byte envelope:

| Kind | Total body bytes | Fields |
| --- | ---: | --- |
| 101 | 268, exact | `capacity:u8` at 7; twenty 13-byte records starting at 8 |
| 102 | 21, exact | `capacity:u8` at 7; one 13-byte record starting at 8 |
| 103 | 8, exact | `capacity:u8` at 7; **no record and no slot index** |

Every capacity is validated in **20..40 inclusive** before inspecting the kind
(`0x141705099..0x1417050a2`). Kind 103 is capability/status, never a removal message.
The snapshot requires record indexes exactly 20,21,...,39 in that order, regardless of
capacity (`0x141705160..0x1417051e8`). A delta accepts any one index in 20..39
(`0x141706e60`). Neither parser rejects quest ID zero or imposes a quest-template ID bound.

Each record is `slot:u8 | quest_id:u32 | packed:u32 | timer:u32`. Decode:

```
counters[i] = (packed >> (6 * i)) & 0x3f  // i = 0..3
state = packed >> 24
```

The parser expands the four counts to bytes of an internal u32 and stores the state separately
(`0x141706e73..0x141706ec5`, snapshot equivalent `0x14170517e..0x1417051d6`). The semantic
representation matches the existing `QuestSlotView`: state bit 0 complete, bit 1 failed;
timer is the same u32 deadline field used by stock quest slots. Reuse existing template,
item-objective, timer and completion logic; do not reinterpret the fourth objective as flags.

Stock `ObjectFields` describe slots 0..19 and retain their original layout. Extra records
must live in a session overlay, combined into the UI's logical 40-slot view. Do not extend
the stock update-field array or reinterpret other entities' fields. Native
`BenillaQuestLogCapacity` (`0x1418500c0`) returns the negotiated byte if 20..40, else 20.
The desktop embedded `QuestLogFrame.xml` calls that function for its limit; there is no
mobile dependency in accepting extra quests.

**Policy where native mutation remains unproven:** atomically replace all twenty extra
records on snapshot and one record on delta. Quest ID zero means an empty slot, as in the
existing stock log. A capability change updates the visible/acceptable capacity only;
retain hidden records until an explicit server row/snapshot replaces them. Clear the overlay
and restore capacity 20 across character/session boundaries. Exact native hidden-record
clearing on capacity shrink is **unknown**; do not claim this policy was observed in the EXE.
Snapshot/delta packet semantics and the stock zero-ID sentinel support this conservative
choice without inventing an additional delete command.

The packet decoder's extra-quest variant `0x77` becomes session-event variant `0x81` at
`0x1416e8cbd..0x1416e8d13`; this proves forwarding, not the final app mutation policy.
The unrelated `0x1416ddf20` channel-3 filter checks GUID high bits `0xf110` and a 256-entry
bound: **it is not evidence of completed quest IDs**.

Completed quest history is a separate concern from accepting 40 active quests. The native
admission parser requires `quest_history`; the strings name a two-field
`CharacterQuestHistory` and `completed_quests`. Native Lua `KeldurnGetCompletedQuestIds`
(`0x1418597d0`) reads a separate completed feed, and `0x140823975` fires
`KELDURN_QUEST_HISTORY_UPDATE`. The precise history record keys, update transport and
character-key matching are **not reconstructed here**. Preserve admission metadata; do not
pretend kind 103 or GUID-filter packets deliver this history. Questie, auto-watch planning,
mobile trackers and completed-history QoL can remain outside the extra-slot implementation.
Abandon uses the **stock opcode and physical u8 slot**, including slots 20..39. The native
chain is established end to end:

- `AbandonQuest` registration at `0x1417b75d1` uses descriptor `0x14521c180`, whose callable
  is `0x141851d70`. It checks the marked quest ID against active IDs and enqueues that ID
  in the model's `+0x19d0/+0x19d8/+0x19e0` vector (`0x141851e30..0x141851ed1`).
- App consumer `0x140809290` drains exactly that vector (`0x1408093ec..0x140809425`), scans
  physical slots **0..39** (`0x1408097a0..0x1408097c6`, loop bound `0x28`), and matches the
  queued quest ID. A match queues command variant `0x66` with its slot byte
  (`0x140809964..0x140809987`). It never clears the quest locally.
- Command dispatcher `0x140695340` reads the variant byte. Jump table `0x1458433e8`, index
  `0x66`, resolves to `0x140695e19`; that branch loads byte `[command+1]`, then tail-jumps
  at `0x140695e36` to writer `0x1417187e0`.
- The writer emits **one byte** on `CMSG_QUESTLOG_REMOVE_QUEST`, opcode `0x194`
  (`0x14171880a..0x141718820`), without a twenty-slot clamp.

Keep the stock wire command; do not synthesize a KLDN removal kind. Confirmation must check
that the marked quest still occupies that visible live slot: a stale cached row during a
pending template rebuild, capacity shrink or replacement must not remove another quest.
The server's eventual row update is the authoritative removal.

## Channel 1: client intents

**Native serializers** (`0x14170f2f0..0x14170fba3`):

| Kind | Payload, excluding envelope | Serializer |
| --- | --- | --- |
| 1 | hello version byte `02` (or legacy `01`) | `0x14170f480`, `0x14170fa60` |
| 2 | `roles:u8, count:u8, selected[count]:u16` | `0x14170f870` |
| 3 | empty, leave queue | `0x14170fb20` |
| 4 | empty, request counts | `0x14170f3c0` |
| 5 | `proposal_id:u32, accept:u8` | `0x14170f2f0` |
| 6 | `dungeon:u16, need_tank:u8, need_healer:u8, need_dps:u8` | `0x14170f600` |
| 7 | `dungeon:u16`, set party destination | `0x14170f6f0` |
| 8 | `action:u8`, 1 enter / 2 return | `0x14170f540` |
| 9 | `receive:u8`, CTA preference | `0x14170f7b0` |

Join serializes **at most three** selections; its serializer clamps count to 3. Desktop UI
also keeps up to three choices, with roulette selection 0 exclusive. Roles are a mask:
1 tank, 2 healer, 4 DPS (embedded `KeldurnLFG.xml` role controls and CTA link parser). A
proposal assigns one role; answer sends the currently offered u32 ID, not a dungeon ID.
Do not carry an answer over to a replacement proposal. `GetClassRoles` is a native model
mask getter (`0x1418a4db0`, model `+0x1583`). Its consumer table at `0x14581fb48`, used by
`0x140ae0470`, is `[5,7,4,4,6,0,6,4,4,0,7]` for class IDs 1..11. Thus Warrior=5,
Paladin/Druid=7, Priest/Shaman=6, Hunter/Rogue/Mage/Warlock=4, unused classes=0.
Treat the realm as the final validator of role combinations. Kind 6 takes three counts,
not role masks (`KeldurnLFG.xml:315`, `FindMore(destination,tank,healer,dps)`).

The intent queue is bounded to 16 and requires availability (`0x1418a2980`, checks at
`0x1418a29d5..0x1418a29ed`). Native desktop UI requests counts once on opening and once per
**10 seconds while visible** (`KeldurnLFG.xml:433,442`). No server rate-limit interval is
proven; do not invent a faster periodic poll. Travel is an explicit user action; receiving a
proposal or travel offer never automatically teleports the player.

## Channel 1: server state

**Native receiver:** `0x141703b90..0x141704e78`; its jump table at `0x14584c49c`
maps 101..109 to the entry addresses below. All offsets here are absolute body offsets.
Native often tolerates trailing bytes; typed parsers must bound every read, count and known
suffix before constructing an update. They may preserve unknown trailing/TLV content.

| Kind / entry | Layout |
| --- | --- |
| 101 / `0x141703c0e` | byte 7 count <=64, then records of 13 bytes |
| 102 / `0x141703e70` | byte 7 state (native clamps to 5), byte 8 reason, byte 9 roles, byte 10 selection count <=64, then selected u16 IDs |
| 103 / `0x141703cab` | byte 7 count <=64, then `id:u16` + six u8 counts, 8 bytes/record |
| 104 / `0x141703d27` | >=19 bytes: 7 proposal ID u32, 11 dungeon u16, 13 assigned role u8, 14 new-party bool, 15 members u8, 16 mixed bool, 17 seconds u16 |
| 105 / `0x141703c8a` | >=12 bytes: 7 proposal ID u32, 11 result code u8 |
| 106 / `0x141703ee5` | >=16 bytes: 7 notice code u8, 8 GUID u64 |
| 107 / `0x141703f4b` | >=12 bytes: 7 error code u8, 8 value u32 |
| 108 / `0x141703e16` | >=15 bytes: 7 dungeon u16, 9 action u8, 10 verdict u8, 11 seconds u32 |
| 109 / `0x1417040c4` | >=30 bytes, completion layout below |

Catalog 101 records are `id:u16, lookup_a:u32, lookup_b:u32, suffix:u8, low:u8, high:u8`.
The native append loop `0x141704293..0x141704367` preserves record order and duplicate IDs;
it validates row bounds without adding an ID uniqueness requirement.
The last byte is **not an eligibility boolean**. Native app code computes level eligibility
from low/high (`0x140ae07dc..0x140ae07f7`) and builds a name from a lookup plus optional
suffix (`0x140ae0882..0x140ae0a55`). The exact provenance of both lookup IDs is still being
checked; do not label these arbitrary flags or discard suffix values >1. The suffix table
at `0x14581fb61` / `0x14581fb68` uses 1..14 for Graveyard, Library, Armory, Cathedral, East,
West, North, Purple, Orange, Detention, Lower City, Hordemar, Spiders, Live.
Names are not transmitted in these 13-byte records. Counts 103 are six bytes after the ID:
solo tank/healer/DPS, then group tank/healer/DPS. Native application
`0x140ae0803..0x140ae0840` copies record bytes 2..4 to model row `+0x1d..0x1f`, bytes 5..7
to `+0x20..0x22`; these are the corresponding `GetDungeonInfo` results.

Our name resolver uses the existing `AreaTableCatalog` with a numeric fallback. Identifying
the native optional resource as that catalog remains an **inference** from its 56-byte keyed
rows. A read-only check of the active local `AreaTable.dbc` (object SHA-256
`ac4c33c2ae65d37ab801050adf489ea5286d7dd9f9ebf78e6e5c7120418a3528`, 1081 rows)
confirmed the expected area/map/name tuples: 2437/389/Ragefire Chasm,
1581/36/The Deadmines, 718/43/Wailing Caverns, 209/33/Shadowfang Keep,
796/189/Scarlet Monastery and 2017/329/Stratholme. This validates local name lookup for
known tuples without claiming a live catalog capture or exact native resource type.

For state 102 let `A` follow its selected IDs. Mandatory remainder is 18 bytes:
`A+0 waited:u32, +4 destination:u16, +6 need_tank:u8, +7 need_healer:u8,
+8 need_dps:u8, +9 lockout:u32, +13 stone_ban:u32, +17 leader:bool`.
The names agree with desktop `KeldurnLFG_GetStatus` usage (`KeldurnLFG.xml:153`).
Preserve arrival order; a state before a catalog is valid data, not proof to drop the state.
No native server ordering guarantee was established by the receiver.

Suffix framing (`0x141706fb0`) is `type:u8, len:u16, bytes[len]`; no remainder means no
suffix. A short header or declared length beyond remaining bytes is malformed. Native
interprets type 2 and can ignore other types. For proposal 104, type-2 data has at least
three bytes: travel bool, roulette bool, CTA mask u8.

For state 102, type-2 data has **at least 22 bytes** (`0x141704bca..0x141704e73`):

| Relative offset | Field | Native desktop model / getter |
| ---: | --- | --- |
| 0 | selection u16 | `+0x1514` |
| 2, 4, 6 | tank, healer, DPS counts u16 each | `+0x1516,+0x1518,+0x151a` |
| 8 | roles u8 | `+0x1520` |
| 9 | ETA seconds u32 | `+0x1510` |
| 13, 14 | CTA mask u8, bag state u8 | `+0x1521,+0x1522` |
| 15 | insignias u16 | `+0x151c` |
| 17, 18, 19 | members, capacity, missing-role mask u8 | `+0x1523,+0x1524,+0x1525` |
| 20, 21 | travel, returning bool | `+0x151e,+0x151f` |

The parser's byte/word extraction and the field names exposed by
`KeldurnDungeons_GetStatus` (`0x1418a5f70..0x1418a6641`) jointly identify this layout.
Travel and return flags are independent; a UI must honor the appropriate flag before sending
action 1/2. Without extended state, do not infer permission from party membership alone.

Completion 109: at 7 `id:u64` (must be nonzero), 15 dungeon u16, 17 duration u32,
21 flags u8, 22 bags u16, 24 gold u32, 28 insignias u8, 29 member count <=5.
Each member has GUID u64, NUL-terminated UTF-8 name bounded to 48 bytes, role u8, bot bool.
The bounded string helper is `0x1417070b0`; missing NUL, invalid UTF-8 or oversize is rejected.
The desktop completion formatter names reward bits 1 daily bag, 2 first dungeon, 4 CTA,
8 mercenary assistance, 16 taxi/no rewards, 32 account cap, 64 unavailable/delivery failure
(`KeldurnDungeons.lua:112..126`). Social buttons in the original summary are optional scope.

**Later port difference:** `!!KeldurnPort/CTAHost.lua:9..12,68..76` documents another
server kind 109 with exactly three payload bytes `{receive,ready,saved}`. Build 10's main
parser rejects that short body; distinguish by payload length before decoding. Never consume
three preference bytes as a dungeon-completion ID. Unknown 109 variants leave current state
intact. The later port's BG/social/mobile/telemetry modules are not implementations to copy.

## Required fixtures and manual acceptance

Protocol fixtures cover all length cuts of each known layout; bad count/oversized list;
unknown envelope/version/channel/kind; arbitrary unknown suffix; short suffix header/length;
both kind-109 layouts; maximum binary values; empty snapshot records; quest capacities
19/20/40/41; all four independent 6-bit objective counts and state flags; reordered,
duplicate/out-of-range extra indexes; snapshot atomicity and zero-ID delta clearing.

Session/UI fixtures cover two proposals with different IDs and late answers; countdowns
based on monotonic receipt time; queued solo/party, role selection, decline/leave;
travel allowed/denied/cooldown/return; state before catalog; unavailable peer; bounded handshake
per world connection; reconnect/character reset; capacity shrink and later expansion without
invented server deletion; unchanged stock LFG and stock object-field decoding.

Only the user performs live queueing, proposal acceptance, teleportation, dungeon completion,
and accepting/completing/abandoning/relogging extra quests. Static instructions and synthetic
fixtures do not establish those live outcomes or prove native policy where noted unknown.

The user's manual comparison of frozen build `413574eb` confirmed saved sign-in without a
browser, but its finder remained unavailable and the quest limit showed 20. The official
client on the same staging server showed a working finder and a 40-slot limit. These are
observed results for that build, not a claim that every session must negotiate 40. The mode,
retry and prelude-readiness fixes described here still await a new manual comparison.

## Reproducing static evidence

`scripts/keldurn-gameplay-evidence.py` reads only the specified pinned EXE, checks its
SHA-256, and prints to stdout. Use the existing analysis environment without installs:

```sh
PYTHONDONTWRITEBYTECODE=1 /path/to/workspace/keldurn-analysis/venv/bin/python \
  scripts/keldurn-gameplay-evidence.py \
  /path/to/workspace/Keldurn/KeldurnData/app/10/KeldurnGame.exe \
  disasm 0x141705060 0x141706e60 0x144d426f0
```

Other commands are `range START END`, `bytes VA COUNT`, and `refs STRING...`. Range decoding
starts at an unwind-table function boundary to avoid treating instruction tails as code.
Useful reproductions: `disasm 0x141703b90 0x141706fb0 0x1417070b0 0x1418a5f70`,
`range 0x1406a4830 0x1406a4896`, and `disasm 0x144272060 0x1442877d0`.
For abandon, use `disasm 0x141851d70 0x140809290 0x140695340 0x1417187e0` and
`bytes 0x145843580 4`: this is table base `0x1458433e8 + 0x66 * 4`; sign-extend the
little-endian entry and add it to that base to obtain `0x140695e19`.
Extracted desktop references remain read-only under
`/path/to/workspace/Keldurn/research/keldurn-vs-benilla/embedded-ui`. The later-port references
that used to sit in the install's `castbar/research/web-addons` were removed with that folder.
Do not run the old extraction script in the official install: it writes research files there.
