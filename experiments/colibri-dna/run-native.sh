#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
export IGOR_DNA_NATIVE=1
export IGOR_DNA_COMPACT=1
export IGOR_DNA_FAST=1
export IGOR_DNA_SURFACE=1
export IGOR_DNA_TEMPORAL=1
export IGOR_DNA_RING_CACHE=1
export IGOR_DNA_FAIR_BUDGET=1
export IGOR_DNA_FORKS=1
export IGOR_DNA_BAKED_FORKS=1
export IGOR_DNA_STRAIGHT=0
export IGOR_DNA_SMOOTH_TUBES=1
export IGOR_DNA_MAX_TREES=100
export IGOR_DNA_MAX_TRAVERSAL=500000
export IGOR_WIND=0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/colibri-dna}"
exec cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml -- "$@"
