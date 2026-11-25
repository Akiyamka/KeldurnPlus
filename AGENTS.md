# Keldurn fork: local execution rules

These rules override conflicting upstream workflow/setup instructions below.

- Work only inside `/path/to/workspace`, including this repository and its
  worktrees. Any write outside that tree requires separate explicit user approval
  before execution, including system packages, toolchain installs, user-global
  caches, shell profiles, credentials and keyring state. Reading existing tools
  and caches is allowed; do not treat general task approval as approval to modify
  the host.
- Run builds/tests through `bash scripts/keldurn-build-env.sh ...`. It selects
  already-installed pinned Rust binaries directly and confines Cargo, target,
  temporary files, Python/cache wrappers and XDG writable paths to the project.
  Do not invoke rustup shims or change HOME/CODEX_HOME to simulate isolation.
- Global Cargo registry data may be copied/reflinked into the project cache;
  do not hardlink it, mutate its source, or copy credentials/global Cargo config.
- Each implementation agent works in its own branch/worktree. Root reviews
  agent results and merges reviewed branches locally; agents never merge their
  own work into main or publish code without an explicit request.
- Keep the official Keldurn install, `/path/to/workspace/Keldurn`, read-only: never
  create, edit or delete anything in it, including its `KeldurnData/settings/AddOns`.
  Addon changes go to `.build/state/manual-play/AddOns` or `crates/keldurn-plus/addons`.
  See `/path/to/workspace/AGENTS.md`.
- No unattended login to the player's account; no asset/token/session files in Git.
- This project was called `keldurn-linux`. Some legacy names stay on purpose (the keyring
  `application`, the `.keldurn-linux-owned` marker) and branches still use the old crate path;
  see "Names and the legacy names that remain" in `/path/to/workspace/AGENTS.md`.

# Upstream benilla instructions

A from-scratch World of Warcraft 1.12.1 client in Rust and Bevy. The reference client is the
spec: benilla is a faithful, modern implementation of it, not a place to get creative.

Read, in this order:

1. `docs/METHOD.md` — the rules and how we work. Binding for every session.
2. `docs/MAP.md` — what is built right now, generated from the code. Orient here before
   touching anything.
3. `docs/CONTRIBUTING.md` — what gets in and how a change is judged.

What the real client does comes from [benilla-re](https://github.com/samwhosung/benilla-re), the
reverse engineering of 1.12.1, before you build: clone it beside this repo and grep it, or look an
address up at `https://samwhosung.github.io/benilla-re/?0x5e6853`. `docs/CONTRIBUTING.md`, "The
reference", says how to read it and what to do when it has a gap.

The rest of the root is code and data: `crates/` the workspace, `reference/` benilla-re's
tables vendored at a pinned commit, which the tests check against, `scripts/` the gates and
instruments, `third_party/` vendored code.

@docs/METHOD.md
