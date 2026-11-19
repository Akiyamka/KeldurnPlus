#!/usr/bin/env bash
# Run one command with the shared project SDK; do not edit the host environment.
set -euo pipefail
# Bootstrap Python must not inherit an external bytecode-cache destination.
unset PYTHONPYCACHEPREFIX
export PYTHONDONTWRITEBYTECODE=1
keldurn_script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
if [[ $# == 0 ]]; then
    echo "Usage: $0 command [arguments...]" >&2
    exit 2
fi
keldurn_toolchain_bin=$(python3 "$keldurn_script_dir/keldurn-setup.py" --toolchain-bin)
keldurn_project_dir=$(python3 "$keldurn_script_dir/keldurn-setup.py" --prepare-build-dirs)
keldurn_sdk_root=${KELDURN_SDK:-$keldurn_project_dir/.keldurn-sdk}
python3 "$keldurn_script_dir/keldurn-setup.py" --sdk "$keldurn_sdk_root" >/dev/null
export CARGO_HOME="$keldurn_project_dir/.build/cargo-home"
export CARGO_TARGET_DIR="$keldurn_project_dir/target"
export TMPDIR="$keldurn_project_dir/.build/tmp"
export TMP="$TMPDIR" TEMP="$TMPDIR"
export XDG_CACHE_HOME="$keldurn_project_dir/.build/xdg/cache"
export XDG_CONFIG_HOME="$keldurn_project_dir/.build/xdg/config"
export XDG_DATA_HOME="$keldurn_project_dir/.build/xdg/data"
export XDG_STATE_HOME="$keldurn_project_dir/.build/xdg/state"
export SCCACHE_DIR="$keldurn_project_dir/.build/cache/sccache"
export CCACHE_DIR="$keldurn_project_dir/.build/cache/ccache"
export PYTHONPYCACHEPREFIX="$keldurn_project_dir/.build/cache/python"
unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_BUILD_RUSTC_WRAPPER CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER
unset RUSTUP_TOOLCHAIN
export RUSTC="$keldurn_toolchain_bin/rustc" RUSTDOC="$keldurn_toolchain_bin/rustdoc"
export RUSTFMT="$keldurn_toolchain_bin/rustfmt"
export PKG_CONFIG_SYSROOT_DIR="$keldurn_sdk_root"
export PKG_CONFIG_PATH="$keldurn_sdk_root/usr/lib64/pkgconfig:$keldurn_sdk_root/usr/share/pkgconfig"
export PKG_CONFIG_LIBDIR="$PKG_CONFIG_PATH"
export LIBRARY_PATH="$keldurn_sdk_root/usr/lib64"
export PATH="$keldurn_toolchain_bin:$PATH"
exec "$@"
