#!/usr/bin/env bash
# Capture the fixed Palm Coast sky poses (docs/colibri-sky-plan.md, Stage 0).
#
# Usage: tools/capture_sky_baseline.sh [NAME] [KEY=VALUE...]
#
#   NAME       output folder under target/sky-captures (default: baseline)
#   KEY=VALUE  extra environment for both cloud modes, e.g. IGOR_SKY_HIGH_LAYER=1
#
# Variables already exported in the caller's environment are forwarded too.
# Each cloud mode writes 20 cloudy and 20 clear PNGs, poses.txt, timings.tsv
# and coverage.tsv to target/sky-captures/NAME/seed-SEED/MODE, where SEED is
# IGOR_ATMOS_SEED (default 19). SKY_CLOUD_MODES selects the modes, default
# "atmospheric cumulus". CLOUD_SKY_CASE limits the run to labels containing
# one of its comma-separated parts, e.g. zenith or horizon-sea-noon.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

name=baseline
if (($#)) && [[ "$1" != *=* ]]; then
    name="$1"
    shift
fi
for assignment in "$@"; do
    if [[ "$assignment" != [A-Za-z_]*=* ]]; then
        echo "Expected KEY=VALUE, got: $assignment" >&2
        exit 2
    fi
    export "${assignment?}"
done

seed="${IGOR_ATMOS_SEED:-19}"
root="target/sky-captures/$name/seed-$seed"
for mode in ${SKY_CLOUD_MODES:-atmospheric cumulus}; do
    case "$mode" in
        atmospheric) type=(-u IGOR_CLOUD_TYPE) ;;
        cumulus) type=(IGOR_CLOUD_TYPE=cumulus) ;;
        *) echo "Unknown cloud mode: $mode" >&2; exit 2 ;;
    esac
    out="$root/$mode"
    mkdir -p "$out"
    env | grep -E '^(IGOR_|CLOUD_|WGPU_)' | sort > "$out/environment.txt" || true
    echo "== $mode -> $out"
    env "${type[@]}" WGPU_BACKEND="${WGPU_BACKEND:-vulkan}" CLOUD_CASE=sky \
        CLOUD_CAPTURE_DIR="$out" \
        cargo test --release --locked --offline -p world-client cloud_altitude_sweep \
        -- --ignored --nocapture 2>&1 | tee "$out/run.log"
done
