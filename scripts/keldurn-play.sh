#!/usr/bin/env bash
# Launch the native Keldurn client for normal (user-attended) play.
# Used by the Keldurn Plus desktop menu entry (~/.local/share/applications).
#
# Binary: the newest verified artifact in .build/artifacts (keldurn-plus-<rev>, or
# keldurn-linux-<rev> from before the rename, with a matching .sha256 sidecar),
# checked against that sidecar before launch.
# Override with KELDURN_PLUS_BIN=/path/to/binary.
# State: .build/state/manual-play (settings, AddOns, SavedVariables).
# Data:  the official client's Turtle MPQ chain, opened read-only. Set KELDURN_PLUS_DATA in the
#        environment or in .env at the repository root (ignored by Git).
# Output goes to .build/logs/desktop-launch-<UTC>.log.
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
if [[ -f $root/.env ]]; then set -a; . "$root/.env"; set +a; fi
data=${KELDURN_PLUS_DATA:-}
state="$root/.build/state/manual-play"
logs="$root/.build/logs"

fail() {
    echo "keldurn-play: $*" >&2
    command -v notify-send >/dev/null && notify-send -a "Keldurn Plus" "Keldurn Plus failed to start" "$*" || true
    exit 1
}

[[ -n $data ]] || fail "set KELDURN_PLUS_DATA to the vd-native Data folder (environment or $root/.env)"

bin=${KELDURN_PLUS_BIN:-}
if [[ -z $bin ]]; then
    newest=0
    for candidate in "$root"/.build/artifacts/keldurn-plus-* "$root"/.build/artifacts/keldurn-linux-*; do
        case $candidate in *.json | *.sha256) continue ;; esac
        [[ -f $candidate.sha256 && -x $candidate ]] || continue
        mtime=$(stat -c %Y -- "$candidate")
        if ((mtime > newest)); then
            newest=$mtime
            bin=$candidate
        fi
    done
    [[ -n $bin ]] || fail "no verified keldurn-plus artifact in $root/.build/artifacts"
    (cd -- "$(dirname -- "$bin")" && sha256sum --quiet --check -- "$(basename -- "$bin").sha256") \
        || fail "checksum mismatch for $bin"
fi
[[ -x $bin ]] || fail "client binary not executable: $bin"
[[ -d $data ]] || fail "game data not found: $data"
[[ -d $state ]] || fail "state folder not found: $state"

mkdir -p -- "$logs"
log="$logs/desktop-launch-$(date -u +%Y%m%dT%H%M%SZ).log"

# The client also derives BENILLA_HOME from --state-dir; set both so they agree.
export BENILLA_HOME="$state"
# Keep the GPU shader cache project-local (the same cache earlier manual-play runs warmed).
export MESA_SHADER_CACHE_DIR="$root/.build/xdg/cache/manual-play/mesa"

cd -- "$root"
echo "keldurn-play: $bin (state $state)" >"$log"
exec "$bin" --data "$data" --state-dir "$state" >>"$log" 2>&1
