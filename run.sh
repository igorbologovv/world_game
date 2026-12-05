#!/usr/bin/env bash
# Canonical planetary client launch profile. Change rendering options here.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
root="$PWD"
spawn=saved
prepare_only=0
rebuild_dna=0
baseline=0
while (($#)); do
    case "$1" in
        --spawn)
            if (($# < 2)); then echo "Missing --spawn value" >&2; exit 2; fi
            spawn="$2"; shift 2 ;;
        --baseline) baseline=1; shift ;;
        --rebuild-dna) rebuild_dna=1; shift ;;
        --prepare-only) prepare_only=1; shift ;;
        -h|--help)
            echo "Usage: ./run.sh [--spawn saved|palm-coast|starter-river] [--baseline] [--rebuild-dna] [--prepare-only]"
            exit 0 ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done
case "$spawn" in
    saved|palm-coast|starter-river) ;;
    *) echo "Invalid spawn: $spawn" >&2; exit 2 ;;
esac

# Isolate the planet build from the standalone viewer's exported target path.
export CARGO_TARGET_DIR="$root/target"
export IGOR_PLANT_DNA_DIR="$root/target/colibri-plant-dna"
export BEVY_ASSET_ROOT="$root"
export MANGOHUD=1
# Uncapped by default for GPU performance measurements; optional IGOR_FPS_LIMIT=40.
export MANGOHUD_CONFIG="fps_limit=${IGOR_FPS_LIMIT:-0},frametime"
export WGPU_BACKEND=vulkan
export IGOR_PRESENT_MODE=no_vsync
export IGOR_FRAME_PACING=1
export IGOR_NATIVE_VIEW=0
export IGOR_CINEMATIC=0

# Terrain and complete ocean V4, not the legacy ocean mode.
export IGOR_TERRAIN_POINTS=0
export IGOR_OCEAN_DISABLE=0
export IGOR_WATER_V1=1
export IGOR_WATER_V2=1
export IGOR_WATER_PHYSICS=1
export IGOR_WATER_REAL=1
export IGOR_WATER_OCCLUSION=1

# Forest: tropical HD requires PROC4 with exactly 60M points.
unset IGOR_PACKED_60M_CACHE
export IGOR_PACKED_60M=0
export IGOR_TROPICAL_HD=1
export IGOR_POINT_FOREST=1
export IGOR_PROCEDURAL_POINTS=1
export IGOR_DENSE_POINTS=60000000
export IGOR_POINT_BUDGET=0
export IGOR_SPLAT_RADIUS=0
export IGOR_FOREST_FAR_BANDS=0
export IGOR_FOREST_LIVE_Z=0
export IGOR_FOREST_SMALL_HEADERS=0
export IGOR_FOREST_SHADOW_BASIS=0
export IGOR_FOREST_HIERARCHY=0
export IGOR_FOREST_SHARED_RECIPES=0
export IGOR_FOREST_SHADOW_CACHE=0
# Redraw the 384 m forest shadow cascade every 4th frame (~2 ms GPU saved).
export IGOR_FOREST_SHADOW_FAR_EVERY=4
export IGOR_FOREST_OWNER_MARKS=0
export IGOR_FOREST_PACK_JOBS=1
export IGOR_FOREST_PACK_SEGMENTS=1
export IGOR_FOREST_FUSED=1
export IGOR_FOREST_SPATIAL_LOD=1
export IGOR_FOREST_FAR_SMOOTH=1
export IGOR_FOREST_NEAR_DENSITY=8

# Analytic near-field plants and existing fauna / horizon cover.
export IGOR_PLANT_POINTS=1
export IGOR_PLANT_DNA=1
export IGOR_PLANT_GPU_STATS=1
export IGOR_GROUND_COVER_HORIZON=1
export IGOR_BUTTERFLIES=1
export IGOR_BEES=1
export IGOR_DRAGONFLIES=1
export IGOR_BIRDS=1
export IGOR_GPU_PROFILE=1

prepare_dna() {
    shopt -s nullglob
    local assets=(assets/models/vegetation/procedural_plants/{coastal,ferns,flowers,grasses,shrubs}/*.glb)
    local source json bin name
    local compile="$rebuild_dna" pack="$rebuild_dna"
    if ((${#assets[@]} != 40)); then
        echo "Expected 40 base plant assets, found ${#assets[@]}" >&2
        return 1
    fi
    for source in "${assets[@]}"; do
        name="${source##*/}"; name="${name%.glb}"
        json="$IGOR_PLANT_DNA_DIR/$name.dna.json"
        bin="$IGOR_PLANT_DNA_DIR/$name.dna.bin"
        if [[ ! -s "$json" || "$source" -nt "$json" ||
              tools/plant_dna_compile.py -nt "$json" ||
              tools/parametric_trees/source.py -nt "$json" ]]; then
            compile=1
        fi
        if [[ ! -s "$bin" || "$json" -nt "$bin" || tools/plant_dna_pack.py -nt "$bin" ]]; then
            pack=1
        fi
    done
    if ((compile)); then
        python tools/plant_dna_compile.py --all --out "$IGOR_PLANT_DNA_DIR"
        pack=1
    fi
    if ((pack)); then
        python tools/plant_dna_pack.py --dir "$IGOR_PLANT_DNA_DIR"
    fi
    for source in "${assets[@]}"; do
        name="${source##*/}"; name="${name%.glb}"
        if [[ ! -s "$IGOR_PLANT_DNA_DIR/$name.dna.bin" ]]; then
            echo "Missing packed DNA: $name" >&2
            return 1
        fi
    done
}

launch() {
    if ((baseline && !prepare_only)); then
        export IGOR_PLANT_DNA=0
    else
        prepare_dna
    fi
    if ((prepare_only)); then return 0; fi
    echo "Colibri: spawn=$spawn, ocean=V4, forest=PROC4/60M, plant DNA=$IGOR_PLANT_DNA" 
    echo "Water: V1=$IGOR_WATER_V1 REAL=$IGOR_WATER_REAL OCCLUSION=$IGOR_WATER_OCCLUSION TURBIDITY=${IGOR_WATER_TURBIDITY:-default}"
    # Cargo supplies the shared Bevy library path. Do not execute a stale binary.
    cargo run --release --locked -p world-client -- --spawn "$spawn"
}
# Keep diagnostics in one predictable location and preserve Cargo's exit code.
log=/tmp/colibri-plant-dna.log
if ((baseline)); then log=/tmp/colibri-plant-baseline.log; fi
launch 2>&1 | tee "$log"
