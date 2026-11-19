# Linux build environment

The Keldurn fork starts at Everwood
`0c15de464edfedc93b68013a55a7e238d8a51742`. Preserve Cargo.lock and the Rust
1.98.1 pin with clippy/rustfmt. Setup uses Python 3.11+, the existing C compiler,
pkg-config, DNF, rpmkeys, rpm2cpio and cpio. No sudo is needed.

## Inspect before provisioning

```sh
python3 scripts/keldurn-host-check.py
python3 scripts/keldurn-host-check.py --commands
```

These commands are read-only; missing prerequisites give exit status 1.
The second command prints proposed commands without executing them.
Communicate these changes to the user before provisioning:

- Rustup adds Rust 1.98.1, cargo, standard library, clippy and rustfmt under
  ~/.rustup/toolchains/, using downloads/, tmp/ and update-hashes/. It does not
  update rustup, change the global default, set directory overrides or edit
  shell startup files.
- Two signed Fedora x86_64 development RPMs are downloaded, verified and
  unpacked into the project-local .keldurn-sdk/: alsa-lib-devel-1.2.16.1-1.fc44
  and systemd-devel-259.10-1.fc44. Matching runtime libraries must already be
  installed. The RPM database, /usr, services and host symlinks are unchanged;
  no package scripts run. No reboot is required.
- Cargo later downloads locked dependencies into its user cache and writes
  build artifacts under target/.

## Provision after review

```sh
python3 scripts/keldurn-setup.py --install
bash scripts/keldurn-build-env.sh python3 scripts/keldurn-host-check.py
```

Without --install, setup only validates an existing SDK. DNF selects the exact
packages from official fedora/updates repositories. Temporary metadata, logs
and RPMs stay in a project-local staging directory and are removed after
extraction. rpmkeys must verify signatures and digests with the existing trust
store; setup imports no keys. Missing versions/keys or mismatched runtimes stop
setup without upgrading the host or silently selecting another version.

The SDK is shared beside the common Git directory, not duplicated per worktree.
Only its local linker symlinks point to the existing host runtime libraries.
The wrapper sets pkg-config sysroot/search paths, LIBRARY_PATH and Rust PATH for
its child command; LD_LIBRARY_PATH and the calling shell remain unchanged.
KELDURN_SDK selects another SDK; setup accepts the corresponding --sdk PATH.
Each wrapped build validates pinned runtime versions and SDK contents again;
host updates cannot silently reuse incompatible development files.

## Build

```sh
bash scripts/keldurn-build-env.sh cargo build --locked --release -p benilla --no-default-features
```

Upstream Linux CI requires ALSA/udev development files, the compiler and
pkg-config. Do not add Wayland/X11/xkbcommon development packages, CMake, clang
or a C++ compiler unless a build proves they are required. A failed local SDK
must not silently trigger system-package or container installation.

Keep official Keldurn data read-only, use a separate BENILLA_HOME for runtime
checks, and keep assets, extracted UI, credentials and sessions out of Git.
Automated environment checks never log in to the player's account.
