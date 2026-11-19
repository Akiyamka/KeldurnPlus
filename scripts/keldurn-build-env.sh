#!/usr/bin/env bash
# Run one command with the shared project SDK; do not edit the host environment.
set -euo pipefail
keldurn_script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
keldurn_git_common=$(git -C "$keldurn_script_dir/.." rev-parse --path-format=absolute --git-common-dir)
keldurn_sdk_root=${KELDURN_SDK:-$(dirname -- "$keldurn_git_common")/.keldurn-sdk}
if [[ ! -f "$keldurn_sdk_root/ready.json" ]]; then
    echo "Missing project SDK: $keldurn_sdk_root" >&2
    exit 1
fi
if [[ $# == 0 ]]; then
    echo "Usage: $0 command [arguments...]" >&2
    exit 2
fi
python3 "$keldurn_script_dir/keldurn-setup.py" --sdk "$keldurn_sdk_root" >/dev/null
export PKG_CONFIG_SYSROOT_DIR="$keldurn_sdk_root"
export PKG_CONFIG_PATH="$keldurn_sdk_root/usr/lib64/pkgconfig:$keldurn_sdk_root/usr/share/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LIBRARY_PATH="$keldurn_sdk_root/usr/lib64${LIBRARY_PATH:+:$LIBRARY_PATH}"
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
exec "$@"
