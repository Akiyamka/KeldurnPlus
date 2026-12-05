# Keldurn Plus launcher

The launcher reads an existing vd-native Data folder or a legacy official-launcher resource store. It never downloads,
updates, copies, or converts game assets. Build from the workspace with the prepared
project environment:

```sh
bash scripts/keldurn-build-env.sh cargo build --locked --release -p keldurn-plus --jobs 2
```

Launch through the same wrapper, choosing a project-local state folder:

```sh
bash scripts/keldurn-build-env.sh target/release/keldurn-plus \
  --data /path/to/vd-native/profile/client/Data \
  --state-dir .build/state/player
```

The launcher sets the game's `BENILLA_HOME` to `--state-dir`; settings and addons
stay in that folder. This keeps them separate from the official installation and
other test profiles. Without `--state-dir`, state defaults to `.keldurn-state`
beside the executable.

Other modes, using the resulting executable through the wrapper:

```sh
bash scripts/keldurn-build-env.sh target/release/keldurn-plus --data /path/to/vd-native/profile/client/Data --check-data
bash scripts/keldurn-build-env.sh target/release/keldurn-plus --data /path/to/KeldurnData/Data --check-data --verify-hashes
bash scripts/keldurn-build-env.sh target/release/keldurn-plus --data /path/to/KeldurnData/Data --state-dir .build/state/offline --offline
bash scripts/keldurn-build-env.sh target/release/keldurn-plus --logout
```

`--check-data` checks the selected data source. With a legacy resource manifest,
`--verify-hashes` also streams SHA-256 checks of the manifest and each distinct object.
`--offline` opens the game UI with networking disabled. These two modes never
construct an authentication client, read the keyring, or open a browser.

Game settings stay local; server settings imports and uploads are disabled.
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
admission extensions in memory for negotiated gameplay features.

## KeldurnNarrator

To install Narrator and fetch the CatQuest archives into the chosen client profile, run from the repository root:

```sh
python3 scripts/keldurn-narrator-setup.py --state .keldurn-state
```

See the [Narrator notice](addons/KeldurnNarrator/NOTICE) for attribution and voice-pack terms.

## Desktop dungeon finder

Online startup installs or updates this project's `KeldurnFinder` addon in
`<state>/AddOns/KeldurnFinder`. It is enabled by default in a fresh profile. Only
the launcher's marked files are updated; other addons and extra files are kept.
A pre-existing unowned directory with that name stops startup: choose a fresh
state folder or rename that addon directory before trying again.

Open **Dungeons** on screen or type `/kfinder`. Choose roles and up to three
dungeons; Random is offered only when the server supports it. Party leaders can
search for missing roles or set one party destination. Group proposals require
an explicit accept or decline. Enter and Return buttons submit travel requests;
the server supplies the destination, permission and any refusal. The server's admission
flag selects basic or extended finder support. Basic support still negotiates when
the extended flag is absent or disabled. Controls remain unavailable until a server
catalog arrives; the status distinguishes waiting for that response from a disabled
client profile or being outside the world. Negotiation retries are bounded, and the
window explains when re-entering the world is needed to retry.

The quest log also uses the server's negotiated capacity, from 20 to 40 slots.
The finder is an original desktop interface; it has no mobile or touch controls.

## Manual acceptance

Native world entry and basic ability use have been reported successful. Live
finder, travel/return, completion and expanded quest cycles still require manual
testing. Before replacing the official client, also check normal gameplay,
saved sign-in after a restart and persistence of local settings. Passing local
fixtures does not establish those live outcomes.

## Local tests

Unit tests need no game engine, account, real browser, or real keyring:

```sh
bash scripts/keldurn-build-env.sh cargo test --locked -p keldurn-plus --lib --no-default-features
```

Tests use generated local TLS certificates, loopback servers, an in-memory store,
and a synthetic cancellable child process. Production TLS verification remains
enabled.
