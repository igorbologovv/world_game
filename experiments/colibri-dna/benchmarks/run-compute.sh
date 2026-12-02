#!/usr/bin/env bash
# Run the three coverage-matched profiles described in the demo report.
set -euo pipefail

if [[ $# != 2 ]]; then
  printf 'Usage: %s COLIBRI_DNA_BINARY OUTPUT_DIR\n' "$0" >&2
  exit 2
fi
demo="$1"
output="$2"
mkdir -p "$output"
export IGOR_PROCEDURAL_POINTS=4 IGOR_DENSE_POINTS=1000000 IGOR_POINT_SMOOTH=0
common=(--bench --size 1280x720 --frames 120 --warmup 24)
overview="$output/overview"
records="$output/overview.csv"
: > "$records"

for count in 1 100 1000 7000 10000; do
  radius=1
  stride=1
  if [[ "$count" == 7000 ]]; then
    radius=0
    stride=4
  elif [[ "$count" == 10000 ]]; then
    radius=0
    stride=6
  fi
  IGOR_SPLAT_RADIUS="$radius" IGOR_FOREST_FAR_STRIDE="$stride" \
    IGOR_FOREST_HORIZON_STRIDE="$stride" "$demo" "${common[@]}" --count "$count" \
    --mode proc4 --capture "$overview" --csv "$output/proc4-$count.csv"
  if [[ "$count" == 1 ]]; then
    head -n 1 "$output/proc4-$count.csv" >> "$records"
  fi
  tail -n +2 "$output/proc4-$count.csv" >> "$records"

  density=()
  if [[ "$count" != 1 ]]; then
    budget=5
    if [[ "$count" == 100 ]]; then budget=3; fi
    density=(--no-lod --axis 2 --around 6 --budget "$budget")
  fi
  for mode in dna-hw dna-compute; do
    "$demo" "${common[@]}" --count "$count" --mode "$mode" "${density[@]}" \
      --capture "$overview" --csv "$output/$mode-$count.csv"
    tail -n +2 "$output/$mode-$count.csv" >> "$records"
  done
done

IGOR_SPLAT_RADIUS=1 IGOR_FOREST_FAR_STRIDE=1 IGOR_FOREST_HORIZON_STRIDE=1 \
  "$demo" "${common[@]}" --count 1 --detail --axis 2 --around 16 \
  --capture "$output/close" --csv "$output/close.csv"
