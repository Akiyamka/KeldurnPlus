# Native Keldurn authentication contract (static research)

This is an implementation reference for milestone 1B, not a working login helper.
No client execution, saved-session access, account requests or keyring access were
used. Resource acceptance in 1A remains a prerequisite for implementing login.

The inspected Windows binary is `KeldurnData/app/10/KeldurnGame.exe`, 108835328
bytes, SHA-256
`526525a1fda42740eec81d0854f3a4eb45e6e95e8663aa016b4110d3205821bd`.
Addresses below are preferred virtual addresses with image base `0x140000000`,
before ASLR. They refer to this exact binary, not every Keldurn release.

## Browser authorization

Origin: `https://play.keldurn.com`. The native flow is in `0x140023f50`.
It binds an IPv4 listener to `127.0.0.1:0` and constructs the actual redirect
URI as `http://127.0.0.1:<assigned-port>/callback` (`0x1400249ad`).

Open `https://play.keldurn.com/native/authorize` with these URL-encoded query
parameters (the native append order is shown):

| Parameter | Value | Evidence VA |
| --- | --- | --- |
| `client_id` | `keldurn-desktop` | `0x140024b54`, `0x140024b9c` |
| `redirect_uri` | Exact loopback URI above | `0x140024be9` |
| `response_type` | `code` | `0x140024c80`, `0x140024cc8` |
| `code_challenge` | Base64url without padding of SHA-256 of the verifier string | `0x140024d23` |
| `code_challenge_method` | `S256` | `0x140024db2`, `0x140024dfa` |
| `state` | Independently generated random state | `0x140024e47` |

The verifier and state each originate from 32 random bytes, encoded with
base64url without padding (`0x14002453e`–`0x140024596`,
`0x140024853`–`0x1400248ab`; encoder `0x14001e630`). Hash the encoded verifier,
not the original random bytes. There is no `iss` authorize query parameter in
this construction: `iss` is validated in the callback.

The callback query parser recognizes `state`, `error`, `iss`, `code`.
The native validates the returned state by length and byte comparison
(`0x1400274b3`–`0x140027504`), requires `iss` to equal exactly
`https://play.keldurn.com` (`0x14002750a`–`0x140027552`), and validates the
authorization code as 43 ASCII characters in `[A-Za-z0-9_-]`
(`0x140027575` and the following validation loop). A browser error/cancellation
does not produce a usable authorization code. The native browser wait has a
10-minute timeout; this is not evidence of session/token lifetime.

Use an actual loopback callback request parser and retain the exact redirect
URI/verifier/state for the exchange. Native HTML and HTTP error-page details
are not required for interoperability and have not been reconstructed fully.

## Code exchange

`0x140031610` performs `POST https://play.keldurn.com/api/native/token`.
The native client uses `User-Agent: Keldurn-Desktop/0.1`,
`Accept: application/json`, `X-Requested-With: keldurn`, and
`Content-Type: application/x-www-form-urlencoded`.
The form has five entries:

```text
grant_type=authorization_code
client_id=keldurn-desktop
redirect_uri=<exact URI used for authorization>
code=<validated callback code>
code_verifier=<original encoded verifier>
```

Form construction: `0x1400322b6`/`0x1400322e8` (`grant_type`),
`0x140032368`/`0x14003239a` (`client_id`), `0x140032404` (`redirect_uri`),
`0x1400324a1` (`code`), `0x140032544` (`code_verifier`). The content-type
literal is loaded at `0x140035beb`; the Desktop user agent at `0x1400316f4`.
The static response parser expects:

```json
{"token_type":"KeldurnSession","session_token":"<session>"}
```

`session_token` becomes the account session; it is not a WoW password or an
OAuth Bearer token. No `refresh_token` or `expires_in` string occurs in this
binary. That absence does not establish a server lifetime or exclude an
equivalent renewal mechanism; do not invent a refresh endpoint.

## Account session and HTTP requests

The token-to-cookie mapping is direct and proven. `0x144232e60` requires
exactly 43 ASCII characters `[A-Za-z0-9_-]` and constructs
`Cookie: wr_session=<session_token>` (`0x144232ea4` length,
`0x144232ec3`–`0x144232f59` alphabet, `0x144232f80` formatting).

The account HTTP helper is `0x144223010`. It uses the current session cookie
and `X-Requested-With: keldurn`; its native client uses
`User-Agent: Keldurn-Native/0.1`. These request headers are separate from the
Desktop user agent of code exchange.

| Operation | Method | Expected success | Evidence |
| --- | --- | --- | --- |
| Validate saved/new session and obtain account display name | `GET /api/me` | `200` | Caller `0x140028587`–`0x1400285be`; JSON helper `0x14427e840`, status `0x14427ea7f`; 16 KiB response limit |
| Obtain game admission | `GET /api/play` | `200` | `0x144285fa0`; dispatch `0x144286128`, status `0x1442861b0`; 64 KiB response limit |
| Explicit account logout | `POST /api/native/logout` | `204` | `0x144297a60`; dispatch `0x144297b92`, status `0x144297c0e` |

GET/POST identification uses the native Method constants (play tag 1, logout
tag 2) and the matching [`http` 1.5.0 Method source](https://github.com/hyperium/http/blob/v1.5.0/src/method.rs).
The binary contains the `http-1.5.0` crate path. This is static ABI/source
reconstruction, not a captured request. The account helper inserts the cookie;
there is no evidence requiring a Bearer header or a refresh token.

### Rotation, invalidation and persistence

`0x1442320e0` processes HTTP responses, including `Set-Cookie` headers. It
recognizes `wr_session`, extracts its value before the semicolon, validates a
replacement with `0x144232e60` (`0x144232a3e`) and applies the update through
`0x144232c40` (`0x144232ac9`). It also has an empty/deletion-cookie branch.
`0x144232c40` compares old/new state and invokes the persistence hook on change.
Save the latest accepted token, not just the first code-exchange response.
The exact handling of every `Expires`/`Max-Age` spelling is unresolved.

Status invalidation is explicit at `0x144232158`/`0x144232160`: `401` clears
the session; `403` clears it when a per-request flag is false. The startup
`/api/me`, `/api/play` and logout paths supply false. This must not be
generalized to every possible account endpoint, since the helper also has a
true-flag path. Transport failures have a separate error return before response
processing; an unavailable network is not evidence of expired credentials.
Malformed JSON, an unexpected status, or a malformed cookie is likewise not
proof that the persisted token has expired unless the response separately
contains a native invalidation condition.

The Windows flow loads a DPAPI-protected session (`CryptUnprotectData` call
`0x14002416a`) and saves through `0x14003ac50` (`CryptProtectData` call
`0x14003ad1e`). This was inferred from code; no file was opened/decrypted.
The saved payload is the validated session token. Linux should store its own
session record through Secret Service, as required by the approved plan; do
not import the Windows file or reproduce DPAPI. A normal game shutdown keeps
the account session. Explicit logout calls the endpoint and clears local
state; closing a bridge must not implicitly log the account out.

**Host-write permission:** the user's later rule requires separate explicit
approval before changing anything outside `/path/to/workspace`. Secret
Service/GNOME Keyring writes (create, replace or delete a session record) fall
under that rule even though persistence appeared in the earlier approved
plan. Research and local fixture checks do not authorize those writes; obtain
approval before any real-keyring write test or use.

Server lifetime, whether every response rotates the token, reuse/concurrency
policy and recovery after a failed persistence write remain unobserved.

### `x-keldurn-auth-us`

This is a **response timing header**, not a request authentication secret.
After request completion (`0x144223de1`), the helper looks it up at
`0x144223e60`/`0x144223e7b`, parses an unsigned number, accepts a bounded
value (up to 60000000), and adds it to a metric at `metrics + 0x110`
(`0x144224074`–`0x1442240a5`). The suffix suggests microseconds; the numeric
metric behavior is proven, the unit name is an inference. Do not synthesize
this header for HTTP or WSS admission.

## Game admission

`0x1442877d0` parses the `/api/play` JSON. `user`, `pass`, `realm` are the
credentials/configuration consumed by the normal game launch: the environment
adapter `0x14001f470` returns them as `WOW_USER`, `WOW_PASS`, `WOW_REALM`.
Keep them only in memory. They are distinct from the stored account session.

The native parser also has missing-field errors for admission metadata:

| Field required by native JSON parser | Missing-field branch |
| --- | --- |
| `user` | `0x144288e92` |
| `pass` | `0x144288f0a` |
| `realm` | `0x144288fa5` |
| `faction_admission_mask` | `0x14428931f` |
| `recommended_faction` | `0x144289864` |
| `account_faction` | `0x14428a626` |
| `quest_history` | `0x14428a67b` |

The parser additionally recognizes `faction_lock`, `faction_unlock_level`,
`highest_character_level`, `keldurn_dungeons_client_enable`, `display_name`.
End-of-object handling (`0x144288a10`–`0x144288afe`) has defaults/absence handling
for these other fields; exact type/default reconstruction is incomplete.
Metadata required by the native parser is not thereby an extra SRP credential.
Conversely, the finding that only three values feed the environment adapter
does not establish that faction policy or quest history can be discarded
without changing gameplay. Retain admission metadata for later consumers;
do not fabricate server-policy values or assume its absence is acceptable.

## WSS bridges

`0x144297f20` requires an HTTPS origin, converts it to WSS and constructs:

```text
wss://play.keldurn.com/ws/3724  # login
wss://play.keldurn.com/ws/8085  # world
```

Port selection and `/ws/` formatting: `0x14429871f`–`0x14429876b`.
The native loopback listener `0x1400378f0` binds `127.0.0.1:0` and the bridge
worker is `0x140012870`. The adapter exposes its endpoints as `WOW_HOST` and
`KELDURN_WORLD_HOST`; the latter is consumed at `0x140699750`.
Our own client needs a session-only world endpoint override, since upstream
Everwood does not consume the Keldurn variable automatically.

Handshake construction is `0x144234cc0`, using ordinary WebSocket upgrade
headers plus:

| Header | Value | Evidence VA |
| --- | --- | --- |
| `Cookie` | Current `wr_session=<token>` | `0x14423615e`–`0x144236244` |
| `Origin` | `https://play.keldurn.com` (no trailing slash or explicit default port) | `0x1442362c8`–`0x1442363d0`; construction below |
| `User-Agent` | `Keldurn-Native/0.1` | `0x144236454`–`0x1442364ae` |
| `X-Requested-With` | `keldurn` | Value `0x144236532`, insertion `0x14423659d`; header name in `0x14423a910` at `0x14423a93c` |

Standard header IDs are independently decoded against the matching
[`http` 1.5.0 header source](https://github.com/hyperium/http/blob/v1.5.0/src/header/name.rs):
Cookie 30, Origin 48, User-Agent 70, Set-Cookie 65.
Origin serialization is now traced separately from the base URL, which does
have a trailing slash (`0x14002825b`–`0x140028272`). `0x1442988e1` constructs
the URL origin (`url` 2.5.8); `0x144298928` compares its port against the scheme
default (`https` → 443 at `0x1449756d2`–`0x14497572e`). The default-port branch
uses the encoded `{}://{}` format at `0x1457dc49a`, bytes
`c0 03 3a 2f 2f c0 00`, with scheme and host formatters `0x144658e50` and
`0x144975750`. The alternative format `{}://{}:{}` is at `0x1457dc490`.
The resulting string is copied into the worker at `0x14429950b`–`0x144299522`
and consumed by the header-value constructor without URL reserialization at
`0x1442362df`–`0x1442362ee`. This resolves the trailing-slash uncertainty:
the official account origin header is exactly `https://play.keldurn.com`.
Both handshake success and error response paths pass through the same session
cookie processor (`0x144236779`, `0x144236896`); preserve response cookie
updates even when opening a socket fails. Existing open sockets and subsequent
handshakes must use a shared current session state.

The bridge carries opaque TCP bytes and has a 16 KiB staging buffer
(`0x140012eeb`, `0x140013217`); this buffer is not a WoW packet boundary.
The binary contains `tokio-tungstenite-0.29.0` and standard WS sink/close paths.
The generic native sink `0x14424c180` dispatches through a six-entry table at
`0x14586c0fc`; tag 1 goes to `0x14424c8c8` and loads the binary frame-header
constant `01 00 00 00 00 02 00 00` at `0x144ee96e0`. Tag 0 instead loads
`01 00 00 00 00 01 00 00`; this supports the Text/Binary distinction in the
matching tungstenite message representation. Do not infer Rust enum layout
solely from a different crate version or assume this generic branch proves
which application branch supplies every message.

The worker entry `0x144285ba0` calls `0x144234cc0`; its normal forwarding
future is `0x144243fc0` (sink call `0x144246ee2`), and the close path also
uses `0x14423e3b0`. The complete application Binary/Text/control dispatch,
close-handshake behavior and reconnect policy remain insufficiently
reconstructed to claim wire equivalence. The proposed local runtime checks
are specified in [KELDURN-TRANSPORT-CHECK.md](KELDURN-TRANSPORT-CHECK.md).
They do not require credentials or real-keyring writes, and are not yet run.

## Reproducing the static evidence

The small inspection script only reads the explicitly supplied binary and
prints public literals, fixed instruction windows and raw header/method
constants. It rejects any other EXE hash. Run it with the existing research
Python environment; no packages need installing:

```bash
PYTHONDONTWRITEBYTECODE=1 \
  /path/to/workspace/keldurn-analysis/venv/bin/python \
  scripts/keldurn-auth-evidence.py \
  --exe /home/player/Downloads/Keldurn/KeldurnData/app/10/KeldurnGame.exe
```

The full EXE, game resources, large disassemblies, saved sessions and generated
evidence JSON are intentionally absent from Git. The script is a static
cross-check, not a formal decompiler: bounded windows can end before a full
function, and source interpretation is stated separately above.
