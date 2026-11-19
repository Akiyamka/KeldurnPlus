# Project-local Linux build environment

The project moved to /path/to/workspace/keldurn-linux; its worktrees live in
/path/to/workspace/keldurn-linux-worktrees. Historical reports are not rewritten.
Keep the Everwood pin, Cargo.lock and existing Rust 1.98.1 unchanged.

## Write boundary

Any write outside /path/to/workspace requires separate explicit user approval.
Do not install system packages, update user-global Rust/Cargo state, edit shell
profiles, change HOME/CODEX_HOME or touch credentials without that approval.
The already installed Rust 1.98.1 under ~/.rustup is used read-only through its
direct binaries. No rustup shims are needed. If the pinned toolchain or a required
component is missing, setup fails and asks for approval; it never installs Rust.

## Inspect and build

```sh
python3 scripts/keldurn-setup.py
bash scripts/keldurn-build-env.sh python3 scripts/keldurn-host-check.py
bash scripts/keldurn-build-env.sh cargo build --locked --release -p benilla --no-default-features --jobs 4
```

Setup validates the existing SDK by default. Its explicit --install mode only
provisions SDK files inside the project, never Rust or system RPMs. SDK path
arguments outside the common project directory are rejected, including symlink
escapes. The wrapper creates shared build directories and overrides inherited
external cache/temp paths for its child command:

| Variable | Under the common project root |
|---|---|
| CARGO_HOME | .build/cargo-home |
| CARGO_TARGET_DIR | target |
| TMPDIR, TMP, TEMP | .build/tmp |
| XDG_CACHE_HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, XDG_STATE_HOME | .build/xdg/cache, config, data, state |
| SCCACHE_DIR, CCACHE_DIR, PYTHONPYCACHEPREFIX | .build/cache/sccache, ccache, python |

RUSTC/RUSTDOC/RUSTFMT and PATH select direct installed toolchain binaries;
RUSTC_WRAPPER and RUSTC_WORKSPACE_WRAPPER (including Cargo config env aliases)
are cleared. HOME, CODEX_HOME, desktop runtime connections and LD_LIBRARY_PATH
are not changed. These environment settings confine supported build tools;
they are not an OS sandbox for arbitrary commands or hardcoded external paths.

A global Cargo registry cache may be copied/reflinked into .build/cargo-home/
registry to reuse downloaded public dependencies. Do not hardlink cache data,
modify the source or copy global credentials/config. Relocated target artifacts
may rebuild because generated files still record old paths; do not rewrite
historical logs or generated fingerprints by search-and-replace.

## Local development SDK

The shared .keldurn-sdk contains verified, unpacked exact Fedora x86_64 RPMs:
alsa-lib-devel-1.2.16.1-1.fc44 and systemd-devel-259.10-1.fc44. Their installed
runtime versions must match. Local linker symlinks point to those existing host
runtime libraries; pkg-config receives the local sysroot. Each wrapped command
validates the marker, headers, links and runtime versions again.

Explicit SDK provisioning uses only official fedora/updates repositories,
requires rpmkeys signature/digest verification, runs no RPM scripts and imports
no trust keys. DNF cache/log/persist paths and process TMP/XDG paths are local.
It writes temporary metadata/payloads beneath the project and
never upgrades the host or falls back to a container/system installation.

Keep official Keldurn resources read-only and keep assets/sessions out of Git.
Runtime tests need a separate project-local BENILLA_HOME. No unattended login
uses the player's account. Any future keyring writes need separate approval
under the current write-boundary rule.
