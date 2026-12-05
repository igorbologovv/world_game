# Igor renderer split plan

Status: plan, not started. Owner of the decisions: the project owner. Read
this file and `AGENTS.md` before starting any stage, keep it current, and mark
a stage done only when its acceptance criteria hold on the owner's machine.

## Goal

Move the renderer out of `vendor/igor-renderer` into its own repository so it
can become a product with a documented API, while the game keeps iterating on
it without friction. The visual look is still changing, so the public API must
not freeze yet: the split comes first, the API hardens later.

## Facts (as of `master-renderer` at `e162dc0`)

- `vendor/igor-renderer` is the crate `igor_renderer`, about 13,800 lines of
  Rust and WGSL in 42 files, with 32 `#[test]`s.
- It is a raw **wgpu** library, not a Bevy plugin. Its dependencies are
  `wgpu 30`, `glam 0.27`, `bevy_tasks 0.20`, `bytemuck`, `gltf`, `image`.
  The host supplies the wgpu device, queue, viewport, projection and the color
  and depth attachments (see its README).
- The workspace excludes it and references it as
  `igor_renderer = { path = "vendor/igor-renderer" }`.
- Consumers: `crates/world-vegetation` (19 files, mostly `plant_gpu`,
  `las_import`, `ModelDimensions`, `MeshPart`, `Camera`), `crates/world-terrain`
  (2 files, `terrain`, `PointWork`, `PipelineKey`) and `crates/world-water`
  (1 file, `ocean`).
- It re-exports `glam` (`pub use glam`), and 9 call sites use
  `igor_renderer::glam`. Bevy 0.20 brings its own `glam` version, so the two
  must be kept in sync or the re-export removed.
- The renderer reads about **65 distinct `IGOR_*` environment variables**
  internally. The game crates read about 33 more. Configuration is therefore
  global and process-wide, which an API cannot keep.
- The crate originally came from the private repository
  `igorbologovv/Igor_renderer` at `f75f11e` and has diverged from it since.
- Other branches (`experiment/*`) carry their own `vendor/igor-renderer`
  copies. For example, `experiment/forest-shadow-far-stagger` changes
  `point_gpu.rs` and `point_forest.wgsl` (far shadow cascade every N frames)
  and has not been ported to `master-renderer`.

## Target layout

```text
~/igor-renderer        renderer repository (crate igor_renderer, wgpu core)
~/world-client         game repository
~/bevy_terrain         existing sibling dependency
```

- **Development:** the game depends on the sibling checkout by path:
  `igor_renderer = { path = "../igor-renderer" }`. Edits in the renderer are
  visible in the game immediately, without commits or versions.
- **Pinned integration:** when a combination is known good, the game switches
  to `igor_renderer = { git = "https://github.com/igorbologovv/<repo>", rev = "<sha>" }`.
  That pin is the renderer "release" for the game.
- **Bevy integration** stays in the game crates for now
  (`world-vegetation`, `world-terrain`, `world-water`). Whether a separate
  `igor_renderer_bevy` crate becomes part of the product is an open question
  (below); do not create it before the owner decides.

## Rules for every stage

- One stage per branch. Refactoring stages must not change behaviour: the
  regression captures and GPU timings from Stage 0 must match before and after.
- Small steps. A step that changes many call sites is split per consumer crate.
- Follow `AGENTS.md`. Changes to the workspace `Cargo.toml` and `Cargo.lock`
  are integration changes and land in their own commit with the reason.
- Never claim a result without the captures or numbers. Compare from the same
  camera pose, with no other game instance running (`pgrep -fa world-client`).

## Stages

### Stage 0 — Regression harness for the renderer

Before anything moves, build the safety net that later stages are judged by.

- Fixed forest capture poses at Palm Coast: a trunk and a shrub at 1, 3, 6 and
  12 m; a mid-distance forest view (50–150 m); a far forest view toward the
  horizon (>500 m); one view from 100 m altitude. Two sun elevations.
- For each pose: a PNG and the GPU time of every `igor_*` pass
  (`igor_depth_0..3`, `igor_shadows`, `igor_plant_material`, `igor_resolve`),
  plus the F8 `Camera samples` and `Shadow samples` counts.
- A short camera rotation sequence (8–16 frames) at the mid pose to catch
  shimmer, which single frames do not show.
- One command reproduces everything, following the sky harness in
  `apps/world-client/src/tests/cloud_render/sky.rs` and
  `tools/capture_sky_baseline.sh` on the sky branches.
- A comparison tool reports, per image, the fraction of pixels whose luma
  differs by more than a small threshold, so "identical" is a number.
- Done when: two consecutive runs agree (allowing for asynchronous streaming,
  which the harness must wait out), and the baseline is recorded here.

### Stage 1 — Choose the home and extract with history

- Decide the home (open question 1). Recommendation: reuse
  `igorbologovv/Igor_renderer`, since the crate came from it, and import the
  vendor history into a new branch there rather than overwriting its `main`.
- Extract only `vendor/igor-renderer` with its history:

  ```sh
  git clone --single-branch --branch master-renderer \
      https://github.com/igorbologovv/world_game.git igor-renderer
  cd igor-renderer
  git filter-repo --subdirectory-filter vendor/igor-renderer
  git branch -m master-renderer world-integration
  git remote add origin https://github.com/igorbologovv/Igor_renderer.git
  git push -u origin world-integration
  ```

- Add to the renderer repository: CI that runs `cargo fmt --check`,
  `cargo check --all-targets` and `cargo test`; a `CHANGELOG.md`; the license
  chosen by the owner.
- Done when: the new repository builds and tests pass on CI, and its history
  shows the vendor commits.

### Stage 2 — Switch the game to the sibling checkout

- Replace the workspace path with `../igor-renderer`, remove
  `vendor/igor-renderer` from the game and from the `exclude` list.
- Document the sibling layout in `docs/ARCHITECTURE.md` next to `bevy_terrain`.
- Done when: the Stage 0 captures match and the GPU timings are equal within
  noise.

### Stage 3 — Port pending renderer work

- Port open renderer changes from other branches, starting with the far shadow
  cascade stagger (`IGOR_FOREST_SHADOW_FAR_EVERY`) from
  `experiment/forest-shadow-far-stagger`.
- Decide, with the owner, how experiment branches that still carry a vendor
  copy will be handled: rebased onto the sibling layout, or frozen.
- Done when: the ported changes behave as on their original branch, measured
  with the Stage 0 harness.

### Stage 4 — Typed settings instead of environment variables

- Inventory every `IGOR_*` variable read inside the renderer: name, default,
  range, owner module, whether it is a debug switch or a product setting.
  Record the table here.
- Introduce typed settings structs passed in by the host (for example
  `PointSettings`, `ForestSettings`, `ShadowSettings`, `OceanSettings`,
  `TerrainSettings`), with `Default` impls equal to today's defaults.
- Move environment parsing to the game side, which builds the settings and
  still honours the same variables, so `run.sh` keeps working unchanged.
- Debug-only switches go into a separate `DebugSettings`, not the product API.
- Done per module when: the renderer no longer reads that module's variables,
  and the Stage 0 captures and timings match.

### Stage 5 — Public API surface

- Decide what is public: today `las_import`, `ocean`, `terrain`,
  `terrain_gpu`, `plant_gpu`, `PointRenderer`, `PointRegion`, `PointView`,
  `PointWork`, `PipelineKey`, `RegionDraw`, `Renderer` and the `glam`
  re-export. Make everything else private.
- Resolve the `glam` coupling: either depend on the same `glam` version as
  Bevy and keep the re-export, or remove it and convert at the boundary.
- Document every public item. Add at least one headless example that renders a
  small scene into a PNG, which doubles as an API smoke test.
- Version `0.x`, with a changelog entry per pinned integration.
- Done when: `cargo doc` has no undocumented public items, the example runs,
  and the game builds against the narrowed API.

### Stage 6 — Release flow

- The game pins the renderer by `rev` for integration branches and by path for
  development, as described in "Target layout".
- Done when: one full cycle has been exercised: renderer change, pin update in
  the game, Stage 0 harness green.

## Open questions for the owner

1. Home of the renderer: reuse `Igor_renderer` (recommended) or a new
   repository? What happens to its current `main`?
2. License of the renderer, and whether it will be public.
3. Will a Bevy integration crate be part of the product, or only the wgpu core?
4. Which GPUs form the test matrix besides the owner's RX 6750 XT
   (at least one NVIDIA and, if possible, one Intel)?
5. Which branch is the integration base for the game after the split:
   `master-renderer`, `master`, or a merge of both?
