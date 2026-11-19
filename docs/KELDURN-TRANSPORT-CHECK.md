# Local transport contract checks before live login

These are proposed acceptance scenarios for the future helper, not completed
tests or evidence of the official client's behavior. Milestone 1A still gates
auth implementation. The remaining native uncertainty is application-level
Binary/Text/control dispatch, close/EOF behavior and reconnect/replay policy;
the exact `Origin` header has been resolved statically in
[KELDURN-AUTH.md](KELDURN-AUTH.md).

Use one loopback-only WSS fixture with `/ws/3724` and `/ws/8085` handlers,
plus the helper's two ephemeral loopback TCP listeners. The fixture server
uses a project-local test certificate; the test client trusts that certificate
explicitly for this test. Do not change host trust, `/etc/hosts`, real origins
or the production client's TLS validation. Keep all fixture files inside the
project. The fixture session is the synthetic token `"A" * 43`; use an in-memory
session store and never contact Secret Service, the game or a Keldurn server.
No `user`, `pass`, live account cookie or production game process is needed.

| Scenario | Fixture input / action | Required observable result in our helper |
| --- | --- | --- |
| Upgrade and routing | Accept both WS paths; record HTTP upgrade headers; set `wr_session` to `"B" * 43` on the first successful upgrade | Correct path for each TCP listener; `Origin: https://play.keldurn.com`, Native user agent, `X-Requested-With: keldurn`, synthetic cookie only. The next handshake uses B. No response timing header is sent as an auth credential. |
| Opaque byte transport | Both directions use a sequence containing every byte 0–255, including invalid UTF-8, with lengths 1, 16383, 16384, 16385, 65537. Split TCP writes/reads into 1, 3 and irregular chunks; split incoming WS binary messages with continuation frames and coalesce adjacent messages | WS application data uses binary messages, without JSON/base64 or an added packet header. Concatenated receiver bytes equal sender bytes exactly, in order, including across the 16 KiB staging boundary. Neither TCP reads nor WS messages define WoW packet boundaries. Check total length and hash; do not assert a particular number of data frames. |
| Control frames during traffic | Server sends a binary prefix, Ping with empty and 125-byte payloads, then a binary suffix; also sends an unsolicited Pong | One matching Pong for each server Ping, no control payload bytes forwarded into TCP, and unchanged concatenation of the binary prefix/suffix. Verify with raw frame observation so library auto-pong and an extra application pong cannot both pass. |
| Close, EOF and ownership | Independently trigger WS Close(1000), raw WS EOF, TCP FIN, and local cancellation while either direction is blocked | Finish the close exchange where possible; stop both forwarding directions, deliver EOF/error to the peer, and release listeners/tasks within a bounded test deadline. No duplicate data or replay after disconnect. Whether a new connection is allowed is a separate fresh-handshake check. |
| Failed handshake and state | Return synthetic HTTP 401, 403, 503; drop the TCP/TLS connection before an HTTP response; repeat with a response containing a replacement session cookie | Apply the statically established endpoint invalidation flag and cookie update rules. Preserve the in-memory session on network failure/503 unless a separately accepted session update/invalidation is present. Record which request failed. No browser launch and no keyring write occurs in a transport-only test. |

For unexpected Text messages, choose and document the helper's explicit policy
before implementation (for example, fail the bridge rather than reinterpret
text as game bytes), and test that policy. Its agreement with the native client
is unresolved; a passing local fixture cannot prove such agreement. Likewise,
do not label a chosen reconnect timeout or automatic replay behavior as native
compatibility merely because local tests pass. Replaying a partial authenticated
game stream on a new socket needs protocol evidence.

The minimal result artifact should contain only fixture scenario names,
synthetic header values, byte counts/hashes, observed WS opcodes/control counts,
termination times, and pass/fail. It must explicitly say that no native
comparison or live-account check was performed. The real keyring scenarios
remain separate and require the user's explicit approval for external writes.
