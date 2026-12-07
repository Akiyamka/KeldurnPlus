#!/usr/bin/env bash
# Build the native Keldurn client and publish it as a play artifact:
#   .build/artifacts/keldurn-plus-<rev>          the binary
#   .build/artifacts/keldurn-plus-<rev>.json     build metadata and checks
#   .build/artifacts/keldurn-plus-<rev>.sha256   written LAST: marks it ready
# scripts/keldurn-play.sh (the "Keldurn Plus" menu entry) runs the newest
# artifact that has a .sha256, so a half-built or failed build is never picked.
#
# Usage: bash scripts/keldurn-release.sh [-j N] [--allow-dirty] [--force]
#   -j N           cargo jobs (default: half the CPUs)
#   --allow-dirty  build with uncommitted changes to tracked files
#                  (artifact named <rev>-dirty-<UTC time>)
#   --force        rebuild and replace an existing artifact for this rev
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
common=$(cd -- "$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)/.." && pwd)
artifacts="$common/.build/artifacts"
logs="$common/.build/logs"
# --check-data target: the official vd-native client's Turtle MPQ chain, from KELDURN_PLUS_DATA
# in the environment or in .env at the main checkout's root (see keldurn-play.sh).
if [[ -f $common/.env ]]; then set -a; . "$common/.env"; set +a; fi

jobs=$(( $(nproc) / 2 > 0 ? $(nproc) / 2 : 1 ))
allow_dirty=0
force=0
while (($#)); do
    case $1 in
        -j) jobs=${2:?-j needs a number}; shift 2 ;;
        -j*) jobs=${1#-j}; shift ;;
        --allow-dirty) allow_dirty=1; shift ;;
        --force) force=1; shift ;;
        -h | --help) sed -n '2,14p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "keldurn-release: unknown option $1" >&2; exit 2 ;;
    esac
done

die() { echo "keldurn-release: $*" >&2; exit 1; }

data=${KELDURN_PLUS_DATA:-}
[[ -n $data ]] || die "set KELDURN_PLUS_DATA to the vd-native Data folder (environment or $common/.env)"

source_rev=$(git -C "$root" rev-parse HEAD)
rev=$(git -C "$root" rev-parse --short=8 HEAD)
dirty=0
if [[ -n $(git -C "$root" status --porcelain --untracked-files=no) ]]; then
    ((allow_dirty)) || die "uncommitted changes to tracked files; commit them or pass --allow-dirty"
    dirty=1
    rev="$rev-dirty-$(date -u +%Y%m%dT%H%M%SZ)"
fi

name="keldurn-plus-$rev"
out="$artifacts/$name"
if [[ -e $out.sha256 ]] && ((!force)); then
    echo "keldurn-release: $name is already published (use --force to rebuild)"
    exit 0
fi

mkdir -p -- "$artifacts" "$logs"
build_log="$logs/keldurn-release-$rev-build.log"
started=$(date -u +%Y-%m-%dT%H:%M:%SZ)
build_cmd=(cargo build --locked --release -p keldurn-plus "-j$jobs")

echo "keldurn-release: building $rev with ${build_cmd[*]} (log: $build_log)"
cd -- "$root"
if ! bash scripts/keldurn-build-env.sh "${build_cmd[@]}" 2>&1 | tee "$build_log"; then
    die "build failed, see $build_log"
fi
finished=$(date -u +%Y-%m-%dT%H:%M:%SZ)

built="$common/target/release/keldurn-plus"
[[ -x $built ]] || die "build reported success but $built is missing"

# Publish: copy to a temporary name (no .sha256 yet, so the launcher ignores it),
# check it, then move into place and write the .sha256 marker last.
rm -f -- "$out.sha256"
tmp="$out.partial"
cp --reflink=auto -- "$built" "$tmp"
chmod 755 -- "$tmp"

version=$("$tmp" --version) || die "$tmp --version failed"
"$tmp" --help >/dev/null || die "$tmp --help failed"
data_check=$("$tmp" --check-data --data "$data") || die "$tmp --check-data failed"
missing=$(ldd -- "$tmp" | grep 'not found' || true)
[[ -z $missing ]] || die "missing shared libraries: $missing"

sha=$(sha256sum -- "$tmp" | cut -d' ' -f1)
mv -f -- "$tmp" "$out"

python3 -I - "$out.json" <<EOF
import json, os, sys
json.dump({
    "source": "$source_rev",
    "source_describe": "$rev",
    "dirty": bool($dirty),
    "artifact": "$out",
    "sha256": "$sha",
    "bytes": os.path.getsize("$out"),
    "built_utc": "$finished",
    "build": {
        "command": $(printf '%s\n' "${build_cmd[@]}" | python3 -I -c 'import json,sys; print(json.dumps(sys.stdin.read().split()))'),
        "cwd": "$root",
        "via": "scripts/keldurn-build-env.sh",
        "started_utc": "$started",
        "finished_utc": "$finished",
        "log": "$build_log",
        "producer": "scripts/keldurn-release.sh",
    },
    "checks": {
        "version": $(python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$version"),
        "help": "ok",
        "ldd": "no missing libraries",
        "check_data": $(python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$data_check"),
    },
}, open(sys.argv[1], "w"), indent=2)
EOF

tmp_sha=$(mktemp -p "$artifacts" .sha256.XXXXXX)
echo "$sha  $name" >"$tmp_sha"
chmod 644 -- "$tmp_sha"
mv -f -- "$tmp_sha" "$out.sha256"

echo "keldurn-release: published $out"
echo "keldurn-release: the \"Keldurn Plus\" menu entry will run it next time"
