# Colibri sky plan — weather-driven clouds across the planet

Status: Stage 0 baseline recorded (references pending); Stage 1 onward not
started. Owner of the decisions: the project owner. Read this
file before starting any stage, keep it current, and mark a stage done only
when its acceptance criteria hold on the owner's machine.

## Goal

The sky must look like real weather for the place and the time of day, not
like a single showcase cloud. Realism comes first from the right *combination*
of clouds, and only then from the detail of an individual cloud.

The current isolated test clouds (`IGOR_CLOUD_TYPE=parametric`, `disney`,
`les`) are lighting and rendering experiments. A single large cumulus on a
clear sky is not a plausible weather state: towering cumulus grows in a moist,
unstable afternoon and almost never appears alone. Keep these modes as
references, but the product is the planet-wide sky described here.

## Realism rules

These rules are the acceptance test for every stage. A screenshot that breaks
one of them is wrong even if it looks pretty.

1. **Clouds come in populations.** Fair-weather cumulus appears as a field of
   dozens of clouds with a shared flat base at one altitude (the lifting
   condensation level), many small ones and few large ones (roughly a power-law
   size distribution), typically 10–30 % sky cover.
2. **Cloud type follows weather.** Each region is in one weather state (below)
   derived from the Atmospheric Field. Types that do not belong to that state
   do not appear.
3. **Three levels exist independently.** Low (cumulus, stratocumulus, stratus,
   roughly 0.5–2 km base), mid (altocumulus, altostratus, roughly 2–6 km) and
   high (cirrus, cirrostratus, roughly 6–12 km in the tropics). A clear low
   level with thin cirrus above is common and looks natural.
4. **Haze is part of the sky.** Humid tropical air reduces contrast toward the
   horizon. A perfectly crisp horizon reads as fake.
5. **Diurnal cycle.** Over tropical land: clear morning, cumulus from late
   morning, deepest convection in the afternoon, decay in the evening. Over the
   sea: smaller, flatter, more uniform cumulus with a weaker cycle.
6. **Land and sea differ.** Coastlines often show cumulus over land and clear
   air over the water during the day (sea breeze).
7. **Transitions are gradual.** Weather changes by thickening, thinning and
   advection, never by popping. Approaching fronts are announced by cirrus that
   thickens into cirrostratus and altostratus.

## Weather states

The renderer chooses a state per region from Atmospheric Field quantities
(vapor, liquid and ice condensate, uplift, temperature, surface type, local
solar time). Exact thresholds are tuned in stage 2 and recorded here.

| State | Low | Mid | High | Haze | Typical at Palm Coast |
| --- | --- | --- | --- | --- | --- |
| Clear | none | none | none or thin cirrus | light | early morning, dry periods |
| Fair-weather cumulus | Cu humilis / mediocris field, 10–30 % | none | optional cirrus | moderate | most daytime hours |
| Afternoon convection | Cu mediocris + congestus, rare Cb | possible Ac | anvil cirrus | moderate | afternoons over land, wet season |
| Pre-frontal | thinning Cu | Ac → As | Ci → Cs, thickening | increasing | before weather changes |
| Overcast | Sc or St deck, 70–100 % | As possible | hidden | strong | wet season, rainy days |
| Storm | Cb with anvil, Ns | As | anvil | strong, rain shafts | rare |

## Rendering technique per layer

Not every layer needs a volumetric march. Choose the cheapest technique that
holds up from the ground and, where the game allows it, from flight altitude.

| Layer | Technique | Notes |
| --- | --- | --- |
| Low cumulus field | volumetric, existing V2 march | shapes from data (LES) or the parametric morphology, many instances, shared base |
| Stratocumulus / stratus | volumetric layer from a 2D coverage map | lower detail, cheap to march |
| Altocumulus / altostratus | thin 2.5D layer | a single slab with a height profile |
| Cirrus / cirrostratus | 2D textured layer high in the sky | optically thin, negligible self-shadowing; `assets/shaders/planet_clouds.wesl` (legacy spherical cloud material) is a possible starting point |
| Haze | atmosphere parameters | humidity-dependent aerosol density in the existing atmosphere model, no geometry |

## What already exists

Read these before writing new code. Reuse before replacing.

- **Atmospheric Field** (`docs/colibri-atmospheric-field.md`, `crates/world-terrain/src/clouds/atmosphere*`): default
  cloud source; global and regional weather with vapor, liquid and ice,
  surface coupling (ocean, rivers, terrain), solar heating, wind. This is the
  source of weather states.
- **Cumulus morphology** (`IGOR_CLOUD_TYPE=cumulus`, `docs/colibri-cloud-morphology.md`): a cumulus humilis field driven by the
  Atmospheric Field. Evaluate it against the realism rules before building a
  new low-cloud field.
- **Rendering V2** (`docs/colibri-cloud-rendering-v2.md`): volumetric march, temporal resolve, depth-aware HDR
  composite, diagnostics (`IGOR_CLOUD_DEBUG=samples` etc.).
- **Light prefix cache** (`docs/colibri-cloud-parametric.md`, `IGOR_CLOUD_LIGHT_CACHE=1`): three light-aligned optical-depth volumes. On the
  owner's machine it cut the parametric cloud from ~100 ms to ~1.3 ms GPU at
  half resolution. Any new volumetric source should use the same idea instead
  of marching light rays per sample.
- **Real cloud data**: `tools/prepare_colibri_les.py` (UCLA-LES shallow cumulus,
  CC BY 4.0, 25 m grid, thousands of snapshots of a whole cloud field) and
  `tools/prepare_colibri_disney.py` (Disney cloud, CC BY-SA 3.0).
- **Parametric morphology** (`crates/world-terrain/src/clouds/parametric.rs`): seeded kernel hierarchy with presets
  `humilis`, `mediocris`, `congestus`, `dissipating`.

## Constraints

- **Licensing.** LES data may be used for shipped shapes with attribution.
  Disney data is CC BY-SA 3.0: use it as a visual reference only, unless the
  owner decides to accept share-alike for derived assets.
- **Performance budget.** All clouds together, including the high layer and
  haze, should stay within about 3 ms GPU on the owner's machine at the
  default cloud resolution (half width and height). Forest and other passes
  already use most of a 16.7 ms frame.
- **Measure, do not guess.** Never claim a speedup or a visual improvement
  without the numbers or captures below. Compare from the same camera pose.
- **Repository rules.** Follow `AGENTS.md`: one stage per feature branch,
  changes inside `world-terrain` unless agreed, tests and docs with each
  change, existing modes stay selectable.

## How to measure

Run from the repository root. `run.sh` already sets `IGOR_GPU_PROFILE=1` and
writes `/tmp/colibri-plant-dna.log`.

```sh
./run.sh --spawn palm-coast

# Most expensive GPU passes (one sample each)
grep elapsed_gpu /tmp/colibri-plant-dna.log | tail -300 \
  | sed -E 's|.*render/(.*)/elapsed_gpu *: *([0-9.]+)ms.*|\2 \1|' \
  | sort -k2,2 -u | sort -rn | head -15

# One pass over time, to correlate with camera movement
grep "atmospheric_cloud_rendering/elapsed_gpu" /tmp/colibri-plant-dna.log \
  | sed -E 's|^[^T]*T([0-9:]+)\..*: *([0-9.]+)ms.*|\1 \2|' | tail -30
```

`elapsed_gpu` is logged only for frames in which a pass ran. Passes that are
skipped on some frames must be judged by total frame time.

Captures use the existing Vulkan sweep:

```sh
WGPU_BACKEND=vulkan CLOUD_CAPTURE_DIR=target/sky-captures \
  cargo test --release --locked --offline -p world-client cloud_altitude_sweep -- --ignored --nocapture
```

## Stages

Each stage is one branch named `experiment/sky-<stage>`, with its own section
in this file updated at the end: what was done, measured cost, captures,
remaining issues.

### Stage 0 — Baseline and references

- Add fixed capture poses for the sky: Palm Coast spawn looking at the horizon
  over land, over the sea, 45° up, straight up, and one pose from 2 km
  altitude. Morning, noon, afternoon, evening for each.
- Record the current cost of the default Atmospheric Field clouds and of
  `IGOR_CLOUD_TYPE=cumulus` in this file.
- The owner adds reference photographs for each weather state to
  `target/sky-references/` (not committed unless the license allows it).
- Done when: captures are reproducible with one command and the baseline
  numbers are recorded here.

#### Stage 0 result (2026-12-05, branch `experiment/sky-0-baseline`)

Captures and baseline numbers are recorded below. The reference photographs
in `target/sky-references/` are still to be added by the owner.

**One command** (from the repository root, about 2 minutes on the owner's
machine):

```sh
tools/capture_sky_baseline.sh                       # target/sky-captures/baseline/seed-19/{atmospheric,cumulus}/
tools/capture_sky_baseline.sh high-layer IGOR_SKY_HIGH_LAYER=1   # Stage 1 A/B, same poses
IGOR_ATMOS_SEED=7 tools/capture_sky_baseline.sh     # another weather seed → seed-7/
```

The script runs `cloud_altitude_sweep` with `CLOUD_CASE=sky` once per cloud
mode. It forwards the caller's environment plus any `KEY=VALUE` arguments,
and the first argument (if it is not an assignment) names the output folder.
`SKY_CLOUD_MODES` selects the modes (default `atmospheric cumulus`), and
`CLOUD_SKY_CASE=zenith,horizon-sea-noon` limits the run to some captures.
Each mode folder holds `POSE-TIME.png` and the matching `POSE-TIME-clear.png`
(F6 clear sky, same frame), `poses.txt` (headings, terrain profile, solar
times), `coverage.tsv`, `timings.tsv`, `environment.txt` and `run.log`. The
code is in `apps/world-client/src/tests/cloud_render/sky.rs`. All other
sweep cases and cloud modes are unchanged.

**Poses.** All are planet-fixed and derived from the Palm Coast spawn. Headings
are chosen once from the ocean mask: sea is the spawn's look direction
(ocean along the whole 30 km probe), land is 170° from it (no ocean in
30 km).

| Pose | Position | View |
| --- | --- | --- |
| `horizon-land` | spawn, 2 m above ground (12.5 m) | land heading, 2° up |
| `horizon-sea` | beach 2 km seaward, 2 m above ground (4.8 m) | sea heading, 2° up |
| `up-45` | spawn, 2 m above ground | sea heading, 45° up |
| `zenith` | spawn, 2 m above ground | straight up |
| `altitude-2km` | above the spawn, 2,000 m above the reference sphere | sea heading, 5° down |

The sea view is taken from the beach because a 17 m dune 1 km in front of the
spawn hides the sea horizon.

**Times** use the `PresentationSun` override at fixed solar elevations at the
spawn: morning 06:44 local solar time (rising through 15°), noon 12:00
(78.8°), afternoon 15:27 (falling through 40°) and evening 17:47 (falling
through 8°). The sweep holds the weather clock still, so the four times
change only the lighting. The cloud field is the same startup weather in
every capture. Rule 5 therefore cannot be judged from these captures.

**Reproducibility.** Two consecutive runs of the cumulus mode gave identical
`coverage.tsv` values, and every sky-only capture (`up-45`, `zenith`,
`altitude-2km`) was byte-identical. Ground pixels in the two horizon views
differ slightly (up to 5 % of pixels in one palm view) because vegetation
streams asynchronously. The test spends 8 s at both ground positions before
the first capture to keep this small.

**How much cloud.** `coverage.tsv` gives the fraction of all pixels whose
luma changes by more than 0.03 between the cloudy and the clear capture.
The fraction includes ground in the horizon views and thin cloud and
in-cloud fog everywhere. It is a rough upper bound on sky cover, not a cloud
mask. Seed 19 is far from clear, so a second seed was not needed for the
assessment.

| Pose | Atmospheric Field, range over 4 times | Cumulus, range over 4 times |
| --- | ---: | ---: |
| `horizon-land` (about half of the frame is ground) | 22–30 % | 28–32 % |
| `horizon-sea` (about half of the frame is ground) | 39–47 % | 44–50 % |
| `up-45` (sky only) | 81–89 % | 80–82 % |
| `zenith` (sky only) | 61–82 % | 57–60 % |
| `altitude-2km` | 48–55 % | 90–94 % (camera inside the cloud layer) |

**Baseline cost: normal game run.** These are the plan's numbers.
`./run.sh --spawn palm-coast` was run with no other `world-client` running.
The default spawn view was left untouched for 60 s after the first
frame-time report, and the values are medians of the last 30 one-second log
samples (the first value on each line, as in "How to measure"). The setup was
an AMD Radeon RX 6750 XT with RADV, the default Bevy window (1280×720
logical; the log does not record the physical size), the full `run.sh`
profile including the 60M-point forest and the V4 ocean, the cloud buffer at
half width and height, and the weather clock running at the default
`IGOR_ATMOS_TIME_SCALE=8`. The celestial clock started at about 12:51 local
solar time.

| Mode | Cloud passes total | `cloud_ray_march` | Weather cache reconstruction | Frame time | FPS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Atmospheric Field (default) | 0.528 ms | 0.437 ms | 0.017 ms | 14.16 ms | 70.6 |
| `IGOR_CLOUD_TYPE=cumulus` (V2) | 2.697 ms | 2.599 ms | 0.017 ms | 16.22 ms | 61.6 |

"Cloud passes total" is `render/atmospheric_cloud_rendering/elapsed_gpu` or
`render/cumulus_cloud_rendering/elapsed_gpu`. It includes the march,
temporal resolve and depth-aware composite. In the same runs the forest
passes `igor_depth_3` (3.7 ms) and `igor_shadows` (2.8 ms) were the most
expensive passes. The cumulus field alone uses almost the whole 3 ms cloud
budget at this view. The about 2 ms increase in frame time matches its extra
GPU cost.

**Capture-test timings (separate, not the baseline).** `timings.tsv` reports
per-pose medians over 24 frames. These differ from the game run in four
ways. The target is a 1024×576 offscreen image with a 512×288 cloud buffer.
The test has no window, no pipelined rendering and no frame pacing, and it
waits for the GPU after every frame. It uses the default camera tonemapping
and bloom, without `run.sh`'s environment (forest, plant and water switches
at their code defaults). The weather and celestial clocks are frozen. Use
them to compare poses and modes, not as frame cost.

| Pose, cloud passes total: median of the 4 times (range) | Atmospheric Field | Cumulus |
| --- | ---: | ---: |
| `horizon-land` | 0.37 ms (0.33–0.43) | 2.06 ms (1.93–2.52) |
| `horizon-sea` | 1.23 ms (0.89–1.50) | 5.34 ms (4.95–6.75) |
| `up-45` | 0.68 ms (0.43–1.06) | 3.19 ms (2.29–4.13) |
| `zenith` | 0.63 ms (0.41–0.98) | 2.40 ms (1.51–3.37) |
| `altitude-2km` | 2.36 ms (1.72–2.43) | 4.47 ms (3.28–5.53) |

The sea horizon and the in-layer flight view are the expensive cases for
cumulus. Both exceed the 2.5 ms Stage 2 budget.

**Assessment against the realism rules.** This is judged from the seed 19
captures, and both modes break most rules.

1. *Populations* — broken, worst for the Atmospheric Field. The default
   field shows a few large, soft, out-of-focus masses and a gray sheet.
   There are no individual clouds, no flat shared bases and no small
   clouds. Cumulus does read as a field with cauliflower tops and some
   horizontal bases toward the horizon. However, the clouds are similar in
   size, there are no many-small/few-large populations, and cover is far
   above 10–30 %: about 80 % of pixels change at 45° and about 60 % at the
   zenith. The sea horizon is a continuous wall of overlapping cloud.
2. *Type follows weather* — broken. There are no weather states. The default
   field is a single generic density that matches no row of the table. It
   sits between broken stratocumulus and an overcast deck. Cumulus renders
   one family everywhere.
3. *Three levels* — broken. Both modes have only one low shell. There is no
   mid or high cloud, and the clear sky between clouds is a plain gradient.
   The 2 km pose is inside the cumulus layer (whiteout) and just below the
   default field's gray layer, so the "low" level reaches above 2 km.
4. *Haze* — mostly broken. The clear-sky captures show a pale but sharp
   horizon line, and distant terrain keeps its full contrast. Cloud bases
   near the horizon are slightly softened by the atmosphere, but nothing
   depends on humidity. In the 2 km view, the distant cloud band at the
   horizon breaks into a noisy, stippled line instead of fading into haze.
5. *Diurnal cycle* — not testable from Stage 0 captures, because the weather
   is frozen. Only lighting changes with the time of day. Nothing in the
   cumulus field depends on local solar time (its cover is the same at
   06:44 and 17:47).
6. *Land and sea* — not visible. Cloud cover is similar over the land and
   sea headings, and from 2 km the same layer spans the coast and the water.
   No sea-breeze contrast was observed.
7. *Transitions* — not tested. The captures are static.

Rendering problems seen along the way:

- Looking toward the low morning sun, cumulus shows bright, stringy
  filaments instead of a silver lining.
- The default field's evening sky has a teal tint in the cloud gaps near the
  horizon.
- In the capture test the ocean surface is not drawn near the shore at
  ground level, so the sea views show dry seabed with a thin strip of water
  at the horizon. From 2 km the water renders. This belongs to the water
  owner and does not affect the sky judgement.

The rules broken worst are 1 (too much cover and no population), 3 (a single
level) and 4 (crisp horizon). Stage 1 (high layer and haze) and Stage 2
(cumulus field) address them directly.

### Stage 1 — High layer and haze

- Cirrus and cirrostratus as a 2D layer at about 8–12 km, coverage and
  thickness from the Atmospheric Field ice condensate, advected by upper wind,
  lit by sun and sky (forward-scattering halo near the sun is a plus).
- Humidity-dependent haze in the existing atmosphere.
- Done when: a clear-low-level sky with thin cirrus and horizon haze looks
  like the references from all ground poses; cost ≤ 0.5 ms.

`IGOR_SKY_HIGH_LAYER=1` enables the 10 km ice sheet for the default Atmospheric
Field source. With the flag unset, the field still renders its original
volumetric ice deck. The sheet uses filtered ice mixing ratio for coverage and
optical depth, upper-level wind displacement for its texture, and the existing
atmosphere for solar transmission and aerial perspective.

`IGOR_SKY_HAZE=1` enables humidity-dependent Mie scattering for the default
Atmospheric Field source. This flag is independent of the high layer. It uses
relative humidity 250 m above the local mean surface and the existing Bevy
aerosol falloff. The default atmosphere is used when the flag is unset.

Matched `./run.sh --spawn palm-coast` GPU profile on Radeon RX 6750 XT
(Vulkan/RADV, 1280×720 window, 640×360 cloud buffer, frozen weather). The
near-noon spawn pose stayed fixed. Each column is the median of 20 one-second
diagnostic samples. The combined row uses the sum of the four passes per
sample before taking the median.

| GPU time (ms) | Both flags off | Both flags on |
| --- | ---: | ---: |
| Cloud rendering | 0.660 | 0.488 |
| Atmosphere LUTs | 0.391 | 0.390 |
| Sky draw | 0.050 | 0.050 |
| Atmosphere environment | 0.007 | 0.007 |
| Combined | 1.108 | 0.935 |

The net measured change was −0.173 ms at this pose, within the 0.5 ms
incremental budget. The thin sheet replaces the older ice march and shares
the low-cloud pass. The timing includes that replacement and measures the
steady atmosphere, with humidity fixed. The launcher reported a missing
local `.igor-cache/colibri-tropical-hd/models/island-tree.glb` in both runs,
so these measurements cover the scene rendered by this worktree.

The 1280×720 Vulkan sweep also passed at the shoreline, looking up, backlit,
and from flight altitude. In the four matched sweep poses, the sum of the
same pass medians was 0.439–0.605 ms lower with both flags enabled. The fixed
sunset sweep passed with the sun 3° above the horizon. Workspace `cargo check`
and all 35 terrain and client tests passed, including a run with both flags
enabled. F6 cycled volumetric, legacy, and clear sky in the live client.

At Palm Coast near noon and in the afternoon, thin streaks are visible through
blue openings between the lower clouds. The haze softens contrast in the
lowest part of the sky on the shoreline comparison, while the waterline
remains distinct. The high streaks take on warmer light toward the evening
sun. The morning flight and matched 2.35 km sweep show that the thin blue
horizon line seen through the lower cloud deck in the baseline is still
visible with both flags enabled.

Captures are in `target/sky-1-captures/both/`, `final-ground/`, and
`final-sunset/` under the same captures directory. Launch logs are in
`target/sky-1-logs/baseline.log` and `target/sky-1-logs/both.log`.
Visual acceptance is pending. The seeded Palm Coast views still contain
substantial low cloud, and this worktree has no `target/sky-references/`
photographs for judging the clear-low-level case from all ground poses.

### Stage 2 — Fair-weather cumulus field

- Evaluate `IGOR_CLOUD_TYPE=cumulus` against rules 1–3. Decide: improve it, or
  build the field from a library of shapes.
- Shape library option: extract many individual clouds from LES snapshots
  (connected components of liquid water), store them as small volumes, place
  instances where the field says fair-weather cumulus, snap their bases to a
  shared condensation level, scale by a power-law size distribution.
- Add the minimum procedural detail needed at the 25 m LES resolution. The
  Disney `sixteenth` level of detail (≈27 m voxels) was judged acceptable by
  the owner, which suggests 25 m shapes are a workable base.
- Use the light prefix cache idea for lighting.
- Done when: from the spawn the sky shows a plausible cumulus field, no single
  dominant cloud, shared bases, cover within the state's range; clouds ≤ 2.5 ms.

### Stage 3 — Diurnal cycle, land and sea

- Coverage and cloud depth follow local solar time and surface type, driven by
  the field's surface heating rather than a script.
- Done when: a time-lapse capture over one day shows clear morning, cumulus
  growth, afternoon maximum, evening decay, and smaller marine cumulus.

### Stage 4 — Mid level and overcast

- Altocumulus / altostratus slab, stratocumulus / stratus deck with a coverage
  map, darker undersides, diffuse light below the deck.
- Done when: overcast and pre-frontal states match references; ground
  lighting under overcast is plausibly dim and diffuse.

### Stage 5 — Deep convection

- Rare congestus and cumulonimbus where uplift and moisture are high, with an
  anvil that spreads into the high layer. This is where the parametric
  `congestus` preset or Disney-like shapes belong.
- Done when: storms are rare, local, and look grounded in the surrounding
  weather.

### Stage 6 — Transitions

- States blend over time and space as the field evolves. No popping when the
  state changes or when the camera moves.

## Open questions for the owner

- How fast does game time run relative to the weather clock
  (`IGOR_ATMOS_TIME_SCALE`)? This sets how visible transitions are.
- Will players fly through or above the cloud layers? If yes, the mid and high
  layers need more than 2D.
- Which target GPU besides the owner's machine?
- Which reference photographs define the look for each state?
