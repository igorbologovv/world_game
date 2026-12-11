# Planetary geology

The baked cube-sphere atlas supplies continents, islands, basins, and the
large-scale elevation. The offline generator still grades watersheds and
bakes river courses, lake stages, and connected ocean coverage. The geology
runs when the client samples the baked terrain. Existing world assets need
no rebake.

The former local terrain used positive powers of `1 − |noise|` for both
`crags` and `ravines`. These functions peak at the noise zero contour and
raise the ground along it. Both produced ridges with shoulders set by the
interpolated noise field. The new field keeps the broad uplifts and foothill
spurs and gives scarps, cuts, and deposits separate height profiles.

## Coordinates and landforms

The field takes a radial direction `u` and evaluates `p = R × normalize(u)`
in double precision. For a structural band of spacing `L`, its phase is

```text
q(p) = dot(p, n) / L + a F(p) + b J(p)
```

Here `n` is a planet-space joint normal, `F` is a 27 km fold field, and `J`
varies by landform. Two oblique joint sets cross in the uplands. The
phase gradients projected onto the local tangent plane set the local
strike. Each set fades where its cross-strike gradient approaches zero.
Along-strike segmentation changes relief and exposes joints without
creating a separate terrain for each cube face or streaming tile.

Profiles repeat in phase with compact support and matching values and
derivatives at the period boundary. They use cubic smoothstep
`S(a,b,t) = x²(3 − 2x)`, where `x = clamp((t − a)/(b − a), 0, 1)`.

- The scarp profile multiplies a short rising step by a long descending
  shoulder. The resulting block has a steep face, a bench, and a gentler
  backslope. A second joint set breaks up the crest and adds narrow cuts.
- Incision subtracts a broad hollow with a narrower gorge inside it. The
  floor, the side walls, and the shoulders are evaluated from the same
  distance to the channel axis. An offset cut departs from the main
  channel as the along-strike field changes. The two cuts combine as
  `main + (1 − main) × tributary` to cap their depth at junctions.
- Baked elevation contours locate the marine riser. Connected-ocean
  coverage and regional resistance select headlands. Oblique joints break
  up the face along the coast, and the added profile fades inland.
- Deposits use the lower side of each scarp. The apron rises gradually
  toward the face and loses coverage where a channel incises it. At
  walking distance the apron carries irregular bands of loose rock.
  Thin, segmented slabs also create isolated outcrops away from scarps.
- A 94 km lithology field and baked elevation control where the strongest
  uplift occurs. Lithology and folding control resistance. A local
  runoff field controls incision, and less resistant rock opens wider
  gorges. Most lowlands retain their rolling hills, dunes, or wetlands.

| Band | Physical scale | Maximum coefficient before masks |
| --- | --- | --- |
| Regional block and trough | 27–34 km | +440 m and −284 m |
| Mountain face, gorge, and basal apron | 4.6–5.8 km | +520 m, −690 m, and +62 m |
| Cross-cut risers and smaller deposits | 960 m | +116 m, −47 m, and +15 m |
| Marine headlands and aprons | 2.5 km cross-joints, approximately 8 m of source elevation across a resolved riser | +184 m and +12 m |
| Local slabs and scree | 48 m and 8 m | +4.8 m and +0.85 m |
| Visible bedding tone | 630 m, folded | Color only |

The coefficients are multiplied by geographic masks and phase profiles.
Mountain geology fades in between 85 m and 760 m of source elevation.
Marine geology applies from 6 m to 155 m where the ocean atlas reaches a
coastal texel. River, lake, and low-elevation masks suppress relief at
water margins. The existing sediment shelf, channel and bank grading, and
construction pads still apply to the finished height. The terrain is a
radial heightfield and represents steep faces with finite slopes.

## Shared surface queries and rendering

`SurfaceHeights::sample_surface` returns the full radial elevation together
with bedrock exposure, loose talus coverage, and bedding tone.
`SurfaceHeights::sample` returns the elevation from that same evaluation for
collision, walking, and other callers. The geological scores, derived from
the same profiles as the geometry, lower the rootability used by trees,
ferns, and ground cover. Existing water, grade, and climate rules continue
to govern placement. Water and grading suppress exposure where they replace
the procedural face.

`SurfaceHeights::sample_render_surface` also takes a vertex spacing. It
broadens the risers and gorge profiles when their narrow parts approach the
grid spacing and fades each band between 13% and 36% of its period. The
finest tiles and collision use the same resolved shapes. Coarser geometry
keeps the largest block, scarp, and cut profiles as smaller features fade.
`detail_ceiling()` bounds the positive contributions at every spacing
using the maximum lithology and altitude weights over the footprint. Cuts
only reduce height. The shared elevation ceiling also includes the baked
raster, sediment shelves, river grading, and construction.

Terrain workers generate and cache elevations, normals, geology, and a
geometric deviation estimate. The estimate measures departures from a
simplified grid and probes the height change when the next filtered band
appears. The existing quadtree uses the cached estimate with split and merge
hysteresis and bounded streaming. When the resident topology changes, a
fine edge uses the positions and attributes along the adjacent coarse
polyline. The renderer resolves coarse edges first, including across cube
faces, and updates the mesh and Colibri point patch from the same stitched
grid. Material coordinates retain their 128 m origin phase across patches
and floating-origin shifts.

The terrain material passes exposure and talus into the existing
triplanar blend. Bedrock uses the Dark Rock layers and talus uses the gravel
layers in the current mipmapped KTX2 arrays. At distance, mineral coverage
and broad weathering stay visible through the existing planetary palette.
The existing texture periods, source maps, compression, and asset licenses
are listed in the [terrain material documentation](../crates/world-terrain/README.md#texture-sources-and-licenses).
