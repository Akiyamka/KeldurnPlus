# Keldurn Linux launcher

The launcher reads an existing official-launcher resource store. It never downloads,
updates, copies, or converts game assets. Build from the workspace with the prepared
project environment:

```sh
bash /path/to/workspace/keldurn-linux/scripts/keldurn-build-env.sh cargo build -p keldurn-linux
```

Run the resulting `keldurn-linux` executable with:

```sh
keldurn-linux --data /path/to/Keldurn --check-data
keldurn-linux --data /path/to/Keldurn --check-data --verify-hashes
keldurn-linux --data /path/to/Keldurn --offline
keldurn-linux --data /path/to/Keldurn --state-dir /path/to/client-state
keldurn-linux --logout
```

`--check-data` validates the complete active manifest inventory; `--verify-hashes`
also streams SHA-256 checks of the selected manifest and each distinct object.
`--offline` opens the game UI with networking disabled. These two modes never
construct an authentication client, read the keyring, or open a browser.

State defaults to `.keldurn-state` beside the executable. Game settings stay local.
Online mode uses browser PKCE login on first use or confirmed session expiration,
then stores the account session in a dedicated Secret Service record identified by
`application=keldurn-linux` and `origin=https://play.keldurn.com`. It invokes the
existing `/usr/bin/secret-tool`; a canceled unlock or failed save permits a session
in memory for this run. A temporary network failure preserves the saved sign-in.
Normal game exit keeps it, while `--logout` invokes native logout and removes this
application's record. Online mode therefore requires user authorization to use the
browser and Secret Service on hosts where project work has no such permission.

The login/world TCP endpoints bind only to ephemeral IPv4 loopback ports and relay
opaque binary data to the native WSS endpoints. Both directions advance
independently under backpressure. Unexpected text frames fail the affected relay.
A broken relay closes its game TCP connection; it does not replay bytes or resume
an existing game session. A later game connection creates a new handshake. A WSS
403 is checked with `/api/me` before considering the saved session invalid because
the native WSS forbidden-status policy is still unconfirmed.

The account session and admission metadata are retained in memory, and game
credentials are supplied only through the process environment. Tokens and
credentials are not written to launcher state or logs. The launcher retains
admission extensions for later compatibility work; group finder, teleportation,
and extended quests are outside this first launcher implementation.

Unit tests need no game engine, account, real browser, or real keyring:

```sh
bash /path/to/workspace/keldurn-linux/scripts/keldurn-build-env.sh cargo test -p keldurn-linux --lib --no-default-features
```

Tests use generated local TLS certificates, loopback servers, an in-memory store,
and a synthetic cancellable child process. Production TLS verification remains
enabled.
