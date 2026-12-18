# Procedural Planetary Terrain — Mathematical and Architectural Assessment

**Engineering research report** · World Client / Colibri · 18 December 2026

**Decision proposed.** Let geological structure determine where relief belongs. Use regional evolution to connect ridges to valleys and sedimentary plains. Reserve fine geometry for features that change the ground a player crosses, and preserve genuinely level surfaces where deposition or standing water explains them.

## 1. Diagnosis and decision

**Finding.** The present landscape can be steep and locally almost planar at the same time. It has considerable elevation variation at intermediate wavelengths. What it lacks is a dependable relationship between that variation, the geological structure beneath it and the smaller forms a player encounters along a slope.

Three measurements motivate a change in architecture.

- **Where mountains occur.** At 12,404 sampled interior points, the default deformation alone contributed over 1 km at 45.9% of sites with little prescribed relief and 43.9% of sites with strong prescribed relief. The regional mountain controls have little influence on this particular source of high ground.
- **How a slope feels at walking scale.** On seed-42 lowland traverses, the median departure from a fitted straight grade was 1.06 mm over eight consecutive one-metre samples. In quiet interiors the corresponding value was 2.06 mm, despite substantial gradients. The median rises to 23.26 mm in a controlled evaluation of the older detail function on the same interior tracks.
- **What gives relief a direction.** In strong belts the existing ridge mode showed a pronounced cross-range gradient preference over kilometre distances. The default showed little. Switching wholesale to ridge mode would sacrifice much of the intervening relief.

**Recommendation.** Keep the sphere, connected coast, provinces, ridge graph, regional uplift, filtering infrastructure and streamed tiles. Replace the dominant independent positive ridge terms with a shared allocation of relief among structural ridges, eroded flanks, foothills and local rock. Add a separate, bounded ground-shape model conditioned on exposure and sediment cover.

### First design experiment

Compare a folded range and a sediment-covered lowland with and without structurally connected spurs, then independently switch local rock exposure on and off. Keep a flat basin floor as a control. The first change should strengthen the relationship between regional structure and intermediate landforms. The second should alter the ground underfoot without moving a watershed boundary.

**Scope.** These conclusions concern mathematical behavior and unrendered height samples. They do not establish aesthetic preference, prove that all lowlands are deficient or identify a universally correct amount of roughness. The main quantitative comparison is between two modes of the same experiment. Section 2 explains why the renderer’s `main` branch cannot supply a matching planetary height function.

## 2. Revisions and comparison boundary

**Verified.** The review used the existing checkout and its submodule. The following are the local Git objects read during the assessment. Both active branches were `experiment/mountain-coasts`. The client gitlink resolves to the active renderer revision.

| Repository and ref | Immutable commit |
|---|---|
| Client experiment | `068d1315d78e59f25b7932742d378a8b4259c3fe` |
| Renderer experiment | `66613a377e6e48d355c3f93930e71c70a1d534d6` |
| Renderer `main` | `0e83227405f1a1e749a79ae96164818f81b33374` |
| Client `master` | `5e0fb12f1014b5c21feeafd442a3bb35ca29a493` |
| Client `master-renderer` | `db0bbcfd0d4089c5159f7c591709be1a982fc987` |
| Renderer pinned by client `master-renderer` | `23721fee5510ec116814838bb37f89cbb836ea61` |
| Renderer `grand-refactor` | `be4d3bea905f38020b8b0991e6b173d9d0c62785` |

### What main contains

The client has neither a local `main` nor an `origin/main` ref. Its recorded remote default points to `master`. The renderer’s `main` is the merge base of the renderer comparison. It has [point terrain inputs](https://github.com/igorbologovv/colibri-renderer/blob/0e83227405f1a1e749a79ae96164818f81b33374/src/terrain.rs#L1), [resident GPU terrain](https://github.com/igorbologovv/colibri-renderer/blob/0e83227405f1a1e749a79ae96164818f81b33374/src/terrain_gpu.rs#L1) and material noise. It has no `src/planet_generation.rs` or corresponding module tree. The experiment adds 66 files and 32,754 lines there, including tests, climate and hydrology. The `src/terrain.rs` blob is identical across those renderer refs.

Client `master` vendors a source tree. Client `master-renderer` pins a submodule whose terrain.rs and terrain_gpu.rs blobs match renderer `main`. This supports using the older host detail as a historical control. It does not uniquely specify the height patches for `main`.

A direct branch difference in generated height, cut volume or slope would require choosing the surface supplied to `main`. The [hydrology report, Section 20](planetary-hydrology-architecture.md) proposed a matched test. The source comparison resolves the baseline question. The matched native height comparison remains pending a baseline with equivalent generation inputs.

**Evidence convention.** Verified statements describe source. Measurements come from this review’s CPU probes. Estimates use explicit cost assumptions. Models and recommendations describe proposed changes. Cited research supplies precedent, without implying validation on this planet. No branch switch, additional checkout, rendering test or implementation edit was used.

## 3. What changed and what was lost

### What is mathematically comparable on main

**Verified.** Given the same triangle, pixel weights and tile offset, the [main GPU sampler](https://github.com/igorbologovv/colibri-renderer/blob/0e83227405f1a1e749a79ae96164818f81b33374/src/terrain_gpu_common.wgsl#L17) and [experiment sampler](../../vendor/igor-renderer/src/terrain_gpu_common.wgsl#L73) compute the same position-height vector. For raw weights $w$, vertex vectors $a,b,d$ and offset $o$ they use

$$
n_i=\frac{[w_i]_+}{\max(\sum_j [w_j]_+,10^{-30})},\qquad
v=a+(b-a)n_2+(d-a)n_3+o .
$$

The experiment decodes additional diagnostic values, including rock contacts and coastal classes. The common position expression still interpolates the supplied triangle. It cannot restore relief absent from the vertex samples. This is a source identity, with no claim of equal generated inputs or measured pixel equivalence.

### The older host model

**Verified.** The client’s [older offline generator](https://github.com/igorbologovv/world_game/blob/5e0fb12f1014b5c21feeafd442a3bb35ca29a493/crates/world-generation/src/lib.rs#L98) combines fixed-seed Perlin bands, a continental and regional mix weighted 0.82 and 0.18, archipelago ridges, shore thresholds, lowland depressions and a mountain term with a 9,000 m coefficient. Its [runtime sampler](https://github.com/igorbologovv/world_game/blob/5e0fb12f1014b5c21feeafd442a3bb35ca29a493/crates/world-core/src/heights.rs#L121) adds continuous detail to interpolated baked faces, applies water-related adjustments and supports terrain edits.

The [detail function](https://github.com/igorbologovv/world_game/blob/5e0fb12f1014b5c21feeafd442a3bb35ca29a493/crates/world-core/src/terrain_detail.rs#L73) has the same Git blob on `master` and `master-renderer`. The experiment’s [multiscale module](../../vendor/igor-renderer/src/planet_generation/multiscale.rs#L1) explicitly credits the latter. It inherits the large signed and ridged bands and changes their seeding, envelopes, filtering and negative limit. It omits the final [biome-conditioned geometry](https://github.com/igorbologovv/world_game/blob/5e0fb12f1014b5c21feeafd442a3bb35ca29a493/crates/world-core/src/terrain_detail.rs#L161) in the independent geography path. The legacy path still exists.

| Capability | Improvement or cost in the experiment |
|---|---|
| Planet identity | Seeded continents, islands, connected water, dry basins, lithology and structured uplift replace dependence on one baked world in this path. |
| Sampling | Physical coordinates and footprint controls allow continuous refinement. More fields must agree on filtering and topology. |
| Close geometry | Small hummocks, bumps, isolated rock, marsh bowls, wind-shaped dunes and incised hollows lost a direct equivalent in the default inland deformation. |
| Diagnostics | Ridge, material, coast and relief inspection expose mechanisms. Additional payloads consume memory and sampling time. |

### A closer native control

Against renderer [grand-refactor](https://github.com/igorbologovv/colibri-renderer/blob/be4d3bea905f38020b8b0991e6b173d9d0c62785/src/planet_generation.rs), the inland geography, geology, macrorelief, background, mountain and multiscale modules are unchanged. The experiment adds mountain-aware coastal profiles and subsequent river deformation, among other systems. The new cliff, bench, apron and sheltered beach controls are useful precedents. They add evaluation cost and use a separate coastal mountain signal. The inland weakness predates this coastal change. No numerical difference against that ref is claimed.

## 4. The actual composition path

**Verified.** The [launcher](../../apps/world-client/src/ocean_planet.rs#L175) selects the default `Multiscale` deformation unless `ridges` is requested. Geography normally enables river terrain. The measurements isolate the pre-hydrology bed by attaching neither river implementation. The [planet builder](../../vendor/igor-renderer/src/planet_generation.rs#L200) prepares the ridge tree and mountain controls even when the default inland sampler will use the lattice function.

```text
 Continental field → connected domain → baseline bed
          │                                 │
          ├→ geology → broad uplift ────────┤
          │      │         │                ↓
          │      └→ substrate and plains → background
          │                │                ↓
          │          ridge tree       choose ONE mode
          │                └→ ridge profiles OR multiscale
          │                                 ↓
          └──────────────→ coast and bathymetry
                                            ↓
                             optional river deformation
                                            ↓
                               tile samples and queries
```

*Figure 1. The structured ridge model and the default multiscale displacement are alternative inland evaluations. The coast has a separate composition step.*

For positive native land let $z_b$ be baseline height, $U$ broad uplift, $B$ signed background, $p$ coast-faded plain coverage, $f$ footprint and $M$ the multiscale displacement. The [composition](../../vendor/igor-renderer/src/planet_generation.rs#L491) is

$$
b=z_b+U,\qquad t=b+B,\qquad z_{\rm in}=t+(1-p)M(x,b,t,f).
$$

Ridge mode substitutes its own contribution for the last term. The coast can replace or blend the result, then river deformation can change the non-marine bed. In the default, most high-frequency envelopes see $b$, before the background and before any valley incision. They cannot directly respond to the final slope, exposed rock or transported sediment.

**Important distinction.** [sample_baseline](../../vendor/igor-renderer/src/planet_generation.rs#L606) already applies the coast at a 16 m footprint. It is not the raw baseline used in the above identity. The diagnostic `mountain_m` precedes the coast. Subtracting it from final height inside the coast band does not reconstruct the alternative bed.

## 5. Continents, platforms and basins

**Verified.** [Geography preparation](../../vendor/igor-renderer/src/planet_generation/geography.rs#L96) proposes three or four major and two or three minor continental systems, adds archipelagos and selects a weighted sea threshold. The [default target](../../vendor/igor-renderer/src/planet_generation/geography/tuning.rs#L11) is 30% times squared land scale, clamped to 22–36%. The quantile uses a subsample weighted by cosine latitude. It controls broad coverage, not the exact final dry fraction.

### Where large flat areas originate

[Continental uplift](../../vendor/igor-renderer/src/planet_generation/geography.rs#L593) combines the strongest lobe and 20% of the second, multiplied by regional and coastal modulation. [Domain warping](../../vendor/igor-renderer/src/planet_generation/geography.rs#L798) adds three-component quintic lattice fields to unit directions and renormalizes at frequencies 2.7 and 7.1. Continental gains are 0.22 and 0.085, with a second 0.095 and 0.045 warp for detail. The amplitudes are angular-domain controls, not metres.

At lattice vertices the raw score $v$ and threshold $s$ produce a signed margin. After triangle interpolation the dry platform follows a cubic ease.

$$
m_i=\operatorname{clamp}\left(\frac{v_i-s}{0.52s},-1,1\right),\qquad
C=32000m,\qquad z_b=640m^2(3-2m)\quad(m>0).
$$

The [1,024 by 513 vertex lattice](../../vendor/igor-renderer/src/planet_generation/geography.rs#L22) spans roughly 20.8 km per interval at the equator. [Piecewise planar interpolation](../../vendor/igor-renderer/src/planet_generation/geography.rs#L292) shares edges with the connectivity graph. The largest connected low component becomes ocean. Other negative margins retain a dry basin floor of $-D\,e(-m)$ with depth parameter $D$ and the same cubic ease $e$.

**Implication.** Saturated positive margins give exactly 640 m before later terms. The derivative $3840m(1-m)$ vanishes at both ends. Slope can still jump between triangles in the interior of the ramp. The margin $C$ measures normalized continentality, not physical distance from a shore.

**Recommendation.** Keep the connectivity field. Separate it from the long-wavelength elevation prior by adding province-scale tilting, differential subsidence, uplift history and sediment accommodation. Protect the shoreline explicitly. Give dry interiors a history instead of forcing all deep basins toward ocean-floor depth.

## 6. Structural relief and geological information

**Verified.** [Macrorelief](../../vendor/igor-renderer/src/planet_generation/macrorelief.rs#L156) already distinguishes uplift $U$, available relief $R$ and an unoriented tangent moment. Its [placement parameters](../../vendor/igor-renderer/src/planet_generation/macrorelief/tuning.rs#L15) include the following ranges.

| Feature | Horizontal support parameters | Uplift and relief parameters |
|---|---|---|
| Mountain belt | Length 950–2,850 km, width 113–275 km | Height 1,420–3,580 m, relief 920–1,940 m |
| Plateau | Radius 220–570 km | Height 870–2,130 m, relief 325–910 m |
| Massif | Radius 85–212 km | Height 1,160–2,520 m, relief 740–1,550 m |

Multiple positive footprints compose by consuming remaining headroom. For contributions $u_i$ with cap $U_*$, before the final inland fade,

$$
U_{i+1}=U_i+(1-U_i/U_*)u_i,\qquad
U=U_*\left[1-\prod_i(1-u_i/U_*)\right].
$$

The cap is 4,300 m for uplift and 2,500 m for relief. These caps do not bound the final terrain. The [orientation moment](../../vendor/igor-renderer/src/planet_generation/macrorelief.rs#L28) combines axes without the sign ambiguity of averaging vectors. Its dominant axis becomes undefined as competing trends cancel.

### How geology influences shape

[Geology](../../vendor/igor-renderer/src/planet_generation/geology.rs#L41) defines 84 provinces across shields, sedimentary basins, folded belts and volcanic settings. A warped nearest-province query selects a host. [Regional bodies](../../vendor/igor-renderer/src/planet_generation/geology/bodies.rs#L21) overprint lithology. The [twelve rock families](../../vendor/igor-renderer/src/planet_generation/geology/rock.rs#L5) supply resistance, cohesion, permeability, fracture scale, layering, anisotropy, grain size and appearance.

[Local structure](../../vendor/igor-renderer/src/planet_generation/geology.rs#L493) already stretches bedding and fracture fields in inherited frames. The strike controls span 62 km and 440 m. [Bedrock appearance](../../vendor/igor-renderer/src/planet_generation/geology/material.rs#L217) accepts a spatial position. The default inland $M$ receives neither local lithology nor the ridge axis directly. By contrast, the [flank slope limit](../../vendor/igor-renderer/src/planet_generation/geology/rock.rs#L60) for ridge fitting is $(26+34r\sqrt{c})^\circ$ for resistance $r$ and cohesion $c$. These are relative presets. Permeability and strength need calibration before use as dimensional solver inputs.

**Recommendation.** Preserve body identity while blending physical coefficients across ordinary contacts. Use finite displacement only at modeled faults. Directly multiplying height by a discrete rock ID would turn province boundaries into artificial cliffs.

## 7. Background waves and plain suppression

**Verified.** The [background model](../../vendor/igor-renderer/src/planet_generation/background.rs#L11) draws four log-stratified wavelengths per band. Each wave is a product of two sines of oriented spherical phases. Slower cross-phases warp both arguments. A child inherits a scaled unfiltered parent mean, preserving phase as the viewing footprint changes.

| Nominal wavelength range | Band coefficient | Possible role |
|---|---:|---|
| 300–1,500 km | 500 m | Regional tilts and broad swells |
| 30–300 km | 200 m | Intermontane and basin relief |
| 2–30 km | 80 m | Low ridges and rolling terrain |
| 100–2,000 m | 15 m | Local undulation |

The coefficients multiply a four-wave average. They are neither RMS heights nor guaranteed amplitudes at every point. Local wavelength depends on sphere projection and warp derivatives. At fixed footprint the same small set of waves is reused across the globe. This limits the independent patterns available within a particular material or geomorphic setting.

### How the gates interact

Let $q(a,b,x)$ denote clamped quintic smoothstep. Write $c=q(1200,11000,C)$, $a=q(100,1600,R)$ and $w_j$ for the individual plain kernels. With $L$ the blended plain offset, $K$ substrate strength and $W$ the filtered sum,

$$
p_0=(1-a)\left[1-\prod_j(1-w_j)\right],\quad p=cp_0,\quad
p_f=p_0[1-q(61000,130000,f)] ,
$$

$$
B_{\rm raw}=c\,[p_f L+(1-p_f)K(1-0.66a)W] .
$$

[Plain extents](../../vendor/igor-renderer/src/planet_generation/background.rs#L58) are 160–425 km, with core fractions 0.39–0.72. Some offsets are exactly zero. The [negative limiter](../../vendor/igor-renderer/src/planet_generation/background.rs#L243) protects 78% of baseline height as maximum negative excursion. At full cover and low activity both the waves and the default multiscale term can disappear. At high activity the waves weaken even if rock is exposed.

**Diagnosis.** There is genuine deliberate flattening, but its exact cores are too infrequent in the interior sample to explain all smooth ground. A nearly planar hillside can occur outside any plain. Keep geological quiet zones and separate their regional slope, sediment surface and local texture controls.

## 8. Multiscale spectrum and elevation bias

**Verified.** The [default displacement](../../vendor/igor-renderer/src/planet_generation/multiscale.rs#L18) uses independent salted cubic value fields $n_L$ in planet-fixed metres, ridge shapes $r_p(n)=(1-|n|)^p$ and positive parts $[n]_+$. The nominal lattice cell size $L$ is a correlation scale. Neither the cell nor a sharpened ridge is a single sinusoid.

| Term | Cell size | Coefficient and shape |
|---|---:|---|
| Mountain gate | 260 km | $q(-0.16,0.30,n)$ |
| Large ridge | 58 km | 3,900 m, cubic ridge times mountain gate |
| Valleys, foothills | 91, 21 km | 1,180, 440 m signed |
| Rolling, slopes | 5, 1.2 km | 110, 31 m signed |
| Ground, micro | 260, 48 m | 7.5, 1.2 m signed |
| Local gate | 94 km | $q(-0.32,0.13,n)$ |
| Spurs, crags, ravines | 9, 2.8, 1.05 km | 1,420, 360, 75 m with powers 3, 4, 3 |
| Dune terms | 800, 110 m | 18, 2.2 m signed |
| Coastal hills | 1,300, 360 m | 125, 22 m positive part |

The first five rows use the inland envelope $q(30,580,b)$. The local ridge group uses $q(55,240,b)$. Dunes rise over 2–25 m and fade over 45–200 m. Hills rise over 1.5–10 m and fade over 130–350 m. Both coastal groups have already vanished on the 640 m platform. The so-called ravine term adds a positive crest. It does not excavate a connected hollow.

### The mean is part of the landscape

**Derived.** With both inland envelopes fully active, no plain suppression and all bands reduced to their [stored means](../../vendor/igor-renderer/src/planet_generation/multiscale.rs#L10), the remaining positive displacement is

$$
3900(0.433)(0.427)+0.592[(1420+75)0.427+360(0.356)]
=1174.86\ {\rm m}.
$$

That is a coarse-limit calculation, not a measured per-pixel orbital offset. Large positive forms also occur at full resolution. Replacing the terms without transferring their mean into regional uplift would change elevation, climate and drainage together.

## 9. Smooth gradients, sharp exceptions

**Derived from source.** [Value noise](../../vendor/igor-renderer/src/planet_generation/multiscale.rs#L139) interpolates eight independently hashed corners in a Cartesian lattice at position $Rp/L$, for unit direction $p$ and radius $R$. The interpolation weight is $s(t)=3t^2-2t^3$. Its first derivative vanishes at cell faces. Its second derivative changes between adjacent polynomials. The unshaped field is generally $C^1$, whereas the [geography kernel](../../vendor/igor-renderer/src/planet_generation/geography.rs#L809) uses a quintic with continuous second derivatives.

### A scale budget for gradients

Under independent uniform corner values on $[-1,1]$ and uniformly sampled phases, the expected one-axis squared interpolation weights sum to $26/35$. Also $\int_0^1(s')^2dt=6/5$. For a signed band of coefficient $A$,

$$
\sigma_z=\frac{A}{\sqrt3}(26/35)^{3/2}\simeq0.370A,\quad
\sigma_{\partial_x z}=\frac{A}{L}\sqrt{\frac{2}{3}\frac65(26/35)^2}
\simeq0.664\frac{A}{L}.
$$

Thus the 5,000, 1,200, 260 and 48 m bands contribute roughly 1.46%, 1.72%, 1.92% and 1.66% one-axis RMS grade before gating. Curvature scales as $A/L^2$. Large elevation amplitude need not create close-range changes of slope. The last signed band still spans dozens of metres.

**Sharp exceptions.** The ridge powers have one-sided derivatives $+p$ and $-p$ at zero noise. Positive clipping has a derivative jump too. Isolated sharp creases can coexist with long smooth stretches. A quintic kernel alone will not remove those creases. Use physically sized crest rounding and slope-limited scarps.

For raw displacement $y<-k$, $k=t/2$, [valley protection](../../vendor/igor-renderer/src/planet_generation/multiscale.rs#L83) returns $-k-ek/(e+k)$ with $e=-y-k$. The derivative $k^2/(e+k)^2$ approaches zero in deep cuts. This can suppress local structure together with unwanted depth.

**Recommendation.** Keep deterministic hashing and phase stability. Budget height, gradient and curvature separately. Constrain large cuts against verified outlets and material thickness, then apply surface detail within remaining bounds.

## 10. Ridge profiles and mountain coasts

### The alternative mountain path

**Verified.** [Ridge curves](../../vendor/igor-renderer/src/planet_generation/macrorelief/ridges.rs#L24) carry seven controls, prospective crests, branch relations and lateral coordinates. [Profile fitting](../../vendor/igor-renderer/src/planet_generation/mountains.rs#L595) uses resistance, layering, fracture density, structure and slope limits. For normalized lateral distance $r$ on one asymmetric side, [the profile](../../vendor/igor-renderer/src/planet_generation/mountains/profile.rs#L84) is

$$
v=\frac{\sqrt{r^2+\rho^2}-\rho}{\sqrt{1+\rho^2}-\rho},\qquad
\phi(r)=[1-v^\alpha]_+^\beta,\quad 0\le r\le1 .
$$

Side widths scale by $1\pm0.30a$ for asymmetry $a$. Rounding $\rho$ protects the crest. Exponents control top fullness and foot concavity. [Composition](../../vendor/igor-renderer/src/planet_generation/mountains.rs#L330) queries nearby supports, adds contributions and subtracts weighted pair overlaps. Moment-based filtering preserves unresolved profile area better than simply discarding narrow crests.

**Assessment.** This is a useful source of structure, aspect, shoulders and protected valleys. Its finite supports leave many intervening locations with background alone. Uniformly widening every support would close intended valleys. Add a lower-amplitude, directionally inherited foothill domain extending beyond the crest envelope.

### The coast already demonstrates a better transition

The [coastal model](../../vendor/igor-renderer/src/planet_generation/coast.rs#L43) uses signed distance, ten potential warp scales from 32 km to 62.5 m, filtered by footprint, plus a separate [relief spectrum](../../vendor/igor-renderer/src/planet_generation/coast.rs#L958) down to 48 m. Five profile types blend beaches, cliffs, embayments, lowlands and volcanic shores. [Mountain coasts](../../vendor/igor-renderer/src/planet_generation/coast.rs#L399) distribute prominence among bluffs, benches, aprons and a broad ramp. A quintic step of height $H$ and width $w$ has maximum grade $1.875H/w$, explaining the cliff width constraint.

[Near-shore composition](../../vendor/igor-renderer/src/planet_generation/coast.rs#L1067) also changes profile weights in sheltered pockets. That coupling of form, shelter and material is worth extending inland. The reference-height multiscale signal can diverge from the actual inland ridge frame. Connect its controls to the same parent structures while retaining a protected marine contour. Test filtered shoreline movement separately from connectivity.

## 11. Numerical experiment and sampling design

**Measured in this review.** Release CPU probes called the checked-out renderer’s public planet API. The probes were compiled from standard input outside tracked source. They created no graphics device. All probes used the default geographical parameters, 4,000 m depth and $R=3{,}389{,}501.1$ m, with no attached rivers. Compare `Multiscale` and `RidgeProfiles` using the same prepared planet and a change of deformation on a clone.

### Equal-area sampling protocol

For each seed 42, 1 and 73, use $N=32768$ directions indexed from zero. Set $y=1-2(i+0.5)/N$, $\lambda=2.399963229728653i$, $a=\sqrt{1-y^2}$ and $p=(a\cos\lambda,y,a\sin\lambda)$. Retain non-marine centers at zero footprint. The 98,304 directions yielded 10,710, 10,128 and 10,273 dry centers respectively, 31,111 pooled.

Set $e_1$ to the normalized cross product of world Y with $p$, and $e_2=p\times e_1$. For each $e\in\{e_1,e_2\}$ sample $p_\pm=p\cos(l/R)\pm e\sin(l/R)$ at half-spans $l=4^j$ metres, $j=0,\ldots,7$. Compute

$$
g_{l,e}=\frac{z(p_+)-z(p_-)}{2l},\quad
G_l=\sqrt{g_{l,1}^2+g_{l,2}^2},\quad
D_l=\max_e\left|\frac{z(p_+)+z(p_-)}{2}-z(p)\right|.
$$

$G_l$ measures grade. $D_l$ cancels a linear grade. On a smooth patch it approximates half the largest sampled absolute directional second derivative times $l^2$. It misses mixed curvature and is not full principal curvature. Use radial elevation, excluding the geometric curvature of the sphere.

**Extension for landform classification.** Retain the signs of both second differences and sample diagonals in future surveys. For a local Hessian $H$, two axial samples estimate the diagonal entries. The second derivative along $(e_1+e_2)/\sqrt{2}$ estimates $(H_{11}+H_{22})/2+H_{12}$. Opposite eigenvalue signs indicate a local saddle in the detrended surface. A large negative cross-slope value with little along-slope curvature suggests a spur. Check persistence across spans to distinguish a landform from a single sharp lattice crest.

**Interior definition.** Require $C\ge32000$ m at the center and no coastal diagnostic from [the paired sampler](../../vendor/igor-renderer/src/planet_generation.rs#L484). This selects the saturated platform, 12,404 points. Apply selection at the center only. Wider stencils can cross domains. Use the same mask for both modes, pooled point weights and linearly interpolated quantiles. The [existing ignored audit](../../vendor/igor-renderer/src/planet_generation/multiscale/tests.rs#L295) concentrates its profile sample in high-relief systems. The broader design here also tests quiet and low terrain.

## 12. Where relief actually appears

**Measured.** Define quiet interiors by prescribed macrorelief allowance $R_m<100$ m and strong belts by $R_m>800$ m. Neither group is selected by final height. In this section $M$ is the signed contribution reported as `mountain_m`, including any plain suppression.

| Interior metric | Quiet | Strong | All interiors |
|---|---:|---:|---:|
| Centers | 7,122 | 1,746 | 12,404 |
| Median height, default | 1,551 m | 2,988 m | 1,987 m |
| Median height, ridge profiles | 643 m | 2,108 m | 731 m |
| Median default $M$ | 873 m | 814 m | 868 m |
| Default $M>1000$ m | 45.87% | 43.93% | 45.57% |
| Default $G_1>0.30$ | 27.58% | 28.98% | 28.08% |
| Median default $D_{256}$ | 8.88 m | 9.47 m | 8.99 m |

The two groups differ strongly in absolute elevation. The extra relief added by the default has almost the same distribution at these thresholds. Across the interior, the Pearson correlation between $M$ and $R_m$ is $-0.023$, with seed values $-0.012$, $-0.023$ and $-0.036$. This is a linear association, not proof of independence. The code explains the weak coupling. Inland envelopes saturate and the largest gates use independent fields.

### Does the rock family predict local slope?

In the same interior sample, median default $G_1$ was 16.57% for granite (3,904 sites) and 16.60% for shale (221). Median $D_{16}$ was 0.189 and 0.185 m respectively. These similar values give little evidence of a strong contrast in those two metrics. The groups differ in location and exposure. A causal test would swap physical properties at fixed geography, then measure scarps, cross-slope curvature and breakdown into blocks.

### Matched height accounting

For $\delta=z_{\rm multi}-z_{\rm ridge}$ the interior mean difference is +1,136 m, RMS 1,666 m and median absolute difference 868 m. The average default $M$ is +1,145 m. Only 2.06% of interior centers had a ridge-profile contribution above one metre, measured against the common pre-mountain bed. This measures area coverage, not peak quality. Sampling ridge crests deliberately would answer a different question.

Only 172 interior points have exactly zero default $M$, and 40 have both zero $M$ and zero background. Consequently, turning off the explicit plain masks alone cannot explain or repair the observed smoothness.

**Decision.** Differentiate the distribution of gradients and landform types within each structural setting. Avoid globally raising amplitude or simply enabling the sparse ridge mode everywhere.

## 13. Relief across scales and directions

**Measured.** Median midpoint departure $D_l$ in metres over the 12,404 interior centers. The last column subtracts the reported default mountain component at each sample. It is an algebraic diagnostic. At offsets entering the coast it need not equal a separately generated background-only surface.

| Half-span $l$ | Multiscale | Ridge profiles | Default less $M$ |
|---|---:|---:|---:|
| 1 m | 0.00082 | 0.00055 | 0.00055 |
| 4 m | 0.0130 | 0.00877 | 0.00883 |
| 16 m | 0.196 | 0.137 | 0.138 |
| 64 m | 1.825 | 1.437 | 1.443 |
| 256 m | 8.989 | 2.632 | 2.588 |
| 1,024 m | 50.25 | 7.28 | 7.07 |
| 4,096 m | 186.40 | 13.48 | 12.89 |
| 16,384 m | 465.80 | 30.87 | 29.18 |

The default median grows roughly sixteenfold from 1 to 4 m, as expected for smooth second-order behavior. At 1,024 m its P90 is 180 m. There is substantial intermediate amplitude. The missing ingredient is a relationship between adjacent forms and the parent landscape. A high RMS alone cannot distinguish a spur from an unrelated wave.

### Does the slope follow the range?

Use the [dominant macrorelief axis](../../vendor/igor-renderer/src/planet_generation/macrorelief.rs#L40) and its perpendicular as the two stencil axes. Average this signed contrast per point in the 1,746 strong interiors with a defined axis.

$$
J_l=\left\langle\frac{g_\perp^2-g_\parallel^2}
{g_\perp^2+g_\parallel^2+10^{-20}}\right\rangle .
$$

| Mode and reference | 16 m | 256 m | 4,096 m |
|---|---:|---:|---:|
| Default, range axis | −0.032 | −0.002 | +0.053 |
| Ridge profiles, range axis | +0.097 | +0.347 | +0.605 |
| Default, local strike at 16 m footprint | +0.001 | 0.000 | +0.001 |

Positive values favor steeper cross-range slopes. Alignment is a design signal, not a universal target. Different structures can cancel in the mean. Test joint sets separately.

## 14. Lowlands and the walking experiment

**Measured.** For positive continentality and default center elevation between 0 and 200 m, 5,630 points met the criterion. Of these, 69.8% had a coastal diagnostic. Low elevation and low prescribed macrorelief are distinct populations.

| Default elevation | Centers | Median $G_1$ | Median $D_{16}$ | Median $D_{256}$ |
|---|---:|---:|---:|---:|
| 0–200 m | 5,630 | 3.64% | 0.103 m | 2.75 m |
| 200–600 m | 3,510 | 8.21% | 0.169 m | 5.36 m |
| 600–1,200 m | 4,928 | 12.00% | 0.193 m | 7.39 m |
| 1,200–2,500 m | 8,308 | 19.51% | 0.212 m | 10.97 m |
| Above or at 2,500 m | 7,047 | 24.26% | 0.202 m | 11.89 m |

### Traverses at a 2.6 m footprint

Take 64 seed-42 centers per group at evenly spaced ordinal positions, truncating indices from zero through the last qualifying sample in Fibonacci order. Traverse both tangent axes from −500 to +500 m every metre. Remove tracks containing marine samples. Within the first 1,000 samples fit a least-squares line to nonoverlapping blocks of $n$ samples, dropping incomplete blocks. Report pooled median RMS residuals in metres. An eight-sample block spans seven intervals.

| Center selection | Tracks | 8 samples | 32 | 128 | 500 |
|---|---:|---:|---:|---:|---:|
| Lowland | 127 | 0.00106 | 0.0179 | 0.229 | 1.08 |
| Quiet interior | 128 | 0.00206 | 0.0335 | 0.424 | 2.18 |
| Strong interior | 128 | 0.00193 | 0.0317 | 0.356 | 2.55 |
| Nonpositive margin, dry center | 127 | below 0.00001 | below 0.00001 | 0.00003 | 0.00059 |

The last group includes protected basin floors and can include warped coastal land. Continentality alone is an imperfect basin classifier. Among dry negative-height centers with nonpositive margin across all seeds, 99.94% had $D_4<1$ cm. Basin floors need independent sediment and exposure controls.

## 15. Isolating the legacy detail contribution

**Controlled measurement.** Evaluate the client `master` [detail function](https://github.com/igorbologovv/world_game/blob/5e0fb12f1014b5c21feeafd442a3bb35ca29a493/crates/world-core/src/terrain_detail.rs#L73) at the same seed-42 interior directions with fixed 640 m base, zero river coverage and the original 3,389,500 m radius. The standalone probe used the renderer’s vector types with the same arithmetic. Switching the lake coverage argument from zero to one suppresses the final biome term while leaving the underlying bands intact. This is a mask ablation, not a simulated lake.

| Median departure, 3,869 centers | Legacy full | Biome suppressed | Current default |
|---|---:|---:|---:|
| $D_1$ in metres | 0.00786 | 0.00056 | 0.00070 |
| $D_4$ | 0.10935 | 0.00884 | 0.01115 |
| $D_{16}$ | 0.78285 | 0.12932 | 0.16807 |
| $D_{64}$ | 2.70469 | 1.03336 | 1.65414 |
| $D_{256}$ | 11.87683 | 8.97193 | 9.33344 |
| $D_{1024}$ | 54.62075 | 53.66544 | 52.25746 |

Changing only the legacy mask reduces median $D_4$ by a factor of 12.4, but $D_{1024}$ by less than 2%. That isolates a mechanism capable of changing the ground experience while substantially preserving kilometre-scale relief.

```text
  Median detrended RMS • 8 samples • quiet interior tracks
  Current geography   ██                       2.06 mm
  Legacy control      ███████████████████████  23.26 mm
```

*Figure 2. Same directions and tracks. Legacy has a constant base and no footprint filter. Bars are rounded to the nearest millimetre.*

The [legacy bands](https://github.com/igorbologovv/world_game/blob/5e0fb12f1014b5c21feeafd442a3bb35ca29a493/crates/world-core/src/terrain_detail.rs#L161) include 175 m hills, 31 m hummocks and 8.5 m bumps with initial coefficients 13, 2.6 and 0.43 m. Other terms introduce 83 m cuts, 43 m rock, stretched dunes and [small bowls](https://github.com/igorbologovv/world_game/blob/5e0fb12f1014b5c21feeafd442a3bb35ca29a493/crates/world-core/src/terrain_detail.rs#L52). They explain why restoring the entire old terrain is unnecessary.

**Limits.** The current and legacy kernels use different seeds, masks, support and filtering. Only the two legacy columns isolate one factor. The historical function is a scale control, not a target for all landscapes. Unfiltered bumps can alias and its pseudo-channels know nothing about drainage.

## 16. Filtering, normals and visible detail

**Verified.** The active [orbital geography path](../../crates/world-terrain/src/orbital_geography.rs#L45) uses 20 intervals per tile edge, level 17 maximum, 1,200 leaves, split at 6 projected pixels and merge at 4.2. Nominal spacing is $d_L=2R/(20\cdot2^L)$, approximately 2.586 m at level 17, 10.34 m at 15 and 165.5 m at 11. Actual spacing varies with cube projection. The legacy level-19 constant belongs to a different path. [Flight](../../apps/world-client/src/ocean_planet/flight.rs#L28) uses a 2.6 m ground footprint.

The [lattice filter](../../vendor/igor-renderer/src/planet_generation/multiscale.rs#L114) returns $\mu+(1-q(0,c,f/L))(F-\mu)$ with $c=1.65$ for signed fields and 1.05 for shaped ones. Background waves fade for $f/\lambda$ from 0.18 to 0.30. Those are different transfer functions. A global mean preserves expected elevation better than dropping ridges entirely, but it does not reconstruct the local area average of products, caps and gates.

| Footprint | Median absolute change from full resolution, interior | P90 change |
|---|---:|---:|
| 8 m | 0.0025 m | 0.0064 m |
| 32 m | 0.136 m | 0.570 m |
| 128 m | 1.30 m | 3.39 m |
| 512 m | 4.71 m | 14.87 m |
| 2,048 m | 30.88 m | 125.24 m |
| 8,192 m | 128.27 m | 550.69 m |

**Measured.** These changes are intended scale sensitivity, not measured error. To measure error compare with integrated fine terrain at the same footprint, extending the [existing Gaussian test](../../vendor/igor-renderer/src/planet_generation/multiscale/tests.rs#L148) to the whole composition.

### A second bottleneck at ground level

[Normals](../../vendor/igor-renderer/src/planet_generation.rs#L567) return the radial direction on nonpositive dry beds and deep marine beds. On ordinary positive land they use central height differences with step $s=\operatorname{clamp}(0.28f,8,6000)$ m. For a sinusoid along the derivative axis the gain relative to exact slope is $\sin(2\pi s/\lambda)/(2\pi s/\lambda)$. At the finest level a 16 m wave gives zero and an 8–16 m wave can reverse sign. Adding short relief without revisiting normals could make lighting disagree with the bed. The shortest bands also need adequate mesh samples.

## 17. Architecture alternatives

**Design assessment.** Evaluate each option against relief diversity, structural causality, what survives close inspection, continuity at planetary scale and the cost of serving gameplay. No aesthetic comparison has been rendered.

| Approach | Diversity and ground detail | Coherence and drainage | Cost and reuse |
|---|---|---|---|
| A. Adaptive analytic fields | High variation in roughness, limited persistent landform identity | Good continuity with smooth parameters. Random lows can disrupt spill topology. | Low to medium effort. Reuse hashes, envelopes and wave filters. |
| B. Structural feature hierarchy | Strong recognizable ridges, scarps, benches and fans. Fine detail needs separate treatment. | Strong parent-child structure. Route within explicit corridors and test crossings. | Medium to high effort. Reuse ridge curves, profiles, geology and indices. |
| C. Broad numerical evolution | Coherent drainage and erosion where resolved. Small outcrops still require refinement. | Strong process coupling. Resolution and boundaries determine quality. | High offline time and memory. Reuse surveys, routing, climate and erosion. |
| D. Structural plus regional evolution | Distinct formations from ranges to joint blocks. Supports quiet ground. | Shared geological controls, corrected spill paths and conserved sediment. | Highest integration effort. Bounded regional solves and cheap indexed evaluations. |

### Why choose D

A is the fastest experiment for the missing metre-scale spectrum. It cannot alone decide where a ridge ends or which incision has a watershed. B can produce recognizable mountain systems, but isolated profiles can leave featureless gaps. C is effective where water and sediment dominate. Running it globally at visible-ground resolution would spend most of the work outside any observer’s neighborhood.

**Recommendation.** Use B to generate the initial landforms, C only where local evolution changes important terrain, and A for bounded residual variation. Preserve final authoritative features in pages. Reserve true 3D geometry for places where vertical structure matters. If preparation resources are constrained, ship B plus A first with protected storage and routing interfaces. This remains compatible with later regional evolution.

[Hydrology-driven procedural construction](https://www.cs.purdue.edu/cgvlab/www/resources/papers/Genevaux-ACM_Trans_Graph-2013-Terrain_Generation_Using_Procedural_Models_Based_on_Hydrology.pdf) and [uplift plus fluvial erosion](https://doi.org/10.1111/cgf.12820) illustrate distinct starting points. Both inform this choice. Neither determines the planet’s calibration.

## 18. Structural history and relief allocation

**Proposed model.** Store a small ordered history for each regional structure, including emplacement, deformation, relative age, erosion and burial. Use coherent strain domains instead of simulating a complete plate history. Distinguish height inherited from crustal uplift from the amount available to shape peaks and valleys.

```text
 Province and age ──→ fold, fault, intrusion, subsidence
       │                         ↓
       └→ layer resistance → uplift and ridge frame
                                 ↓
              crest → spurs → foothills → depositional toe
                                 ↓
                   drainage and surface evolution
                                 ↓
                     exposure and ground forms
```

*Figure 3. Each child inherits a location, direction and amplitude constraint. The final surface can expose older layers.*

Use a local chart $(s,n)$ along and across a belt. A slowly varying fold and an idealized fault scarp can be written

$$
z_{\rm fold}=A(s,n)\cos\left(2\pi\int_0^n\frac{du}{\lambda(s,u)}+\psi(s)\right),
\quad z_{\rm fault}=\frac{D(s)}2\tanh\left(\frac{n-n_f(s)}{w}\right).
$$

$A$ tapers with shortening, $D$ is throw and $w$ scarp width. At fixed $s$ the maximum cross-scarp grade is $|D|/(2w)$. Enforce that bound against the local slope budget, then weather the scarp according to age. Use displacement of bedding coordinates as well as surface height. Otherwise strata remain visually unbroken across a fault.

### Allocation instead of double uplift

For a target structural mean $\bar z$, relief allowance $R_m$, structural shapes $F_j$ and smooth weights $a_j\ge0$, use

$$
z_{\rm rock}=\bar z+R_m\sum_j a_j(F_j-\mu_j),\qquad \sum_j a_j\le1 .
$$

Estimate $\mu_j$ over a parent support, accounting for spatial weights. Constrain extreme values after centering. Reserve a separate, smaller background allowance for non-orogenic hills. At migration, solve for broad elevation targets by province and drainage constraints. Do not silently add the full old ridge mean to every lowland or remove it everywhere. Re-evaluate relief quantiles, continental tilt and outlet changes together.

## 19. Adaptive fields and directional detail

**Proposed model.** Use nonstationary amplitudes and frequencies controlled by persistent geological fields. Over a local chart $x$, let $F_j$ be a filtered, zero-centered residual, $H(x)$ a local roughness exponent and $A_0$ a material and exposure amplitude.

$$
\delta z=\sum_{j=0}^{J-1} A_j(x)F_j(\xi_j(x)),\qquad
A_j=A_0\,2^{-jH(x)}\,\frac{W_j(x)}{Z(x)} .
$$

A bounded multiplicative cascade $W_{j+1}=\operatorname{clip}(W_j[1+\gamma_j P_j],w_-,w_+)$ transfers parent exposure or curvature $P_j$ to finer bands. $Z$ normalizes the variance or slope allocation. A convex rock shoulder can favor joint blocks, while a buried footslope switches to depositional forms. Use unfiltered parent descriptors for identity at all viewing scales. This is a practical multifractal construction, not a claim that one exponent describes a natural province.

### Give residuals a physical frame

For along-strike unit vector $a$ and cross-strike vector $b$, use a local origin $x_0$ and a bounded warp $v$.

$$
\xi_j(x)=
\left(\frac{a\cdot(x-x_0)}{L_{\parallel,j}},
\frac{b\cdot(x-x_0)}{L_{\perp,j}}\right)+v_j(x).
$$

Large $L_\parallel/L_\perp$ stretches ribs along strike. Transport frames across the sphere, resolve sign with a persistent feature axis, and weaken anisotropy when the moment cancels. Avoid rotating absolute planetary coordinates by a rapidly changing direction. The derivative of that rotation can dominate the apparent frequency. Use overlapping charts with shared seeds, integrated phase or sparse oriented kernels. [Sparse Gabor convolution](https://graphics.cs.kuleuven.be/publications/LLDD09PNSGC/) offers direct control over orientation and bandwidth for selected patches.

**Constraint.** In a local metric chart bound the derivative norm of a physical warp below one where injectivity is required. Filter against the transformed footprint using the warp Jacobian. Budget slopes using $\sum_j A_j^2/L_j^2$ for weakly correlated terms and verify actual peaks. Correlated ridges and envelope derivatives need explicit bounds. With halved wavelengths and $H<1$, per-band slope grows as $2^{j(1-H)}$.

## 20. Transitions and material-controlled form

**Recommendation.** Transition through changes in process, support and exposure. A single height blend can create a synthetic ridge where two otherwise plausible fields fade into one another.

$$
z=(1-w)z_a+wz_b,\quad
\nabla z=(1-w)\nabla z_a+w\nabla z_b+(z_b-z_a)\nabla w .
$$

A quintic crossfade over width $L$ can add grade up to $1.875|\Delta z|/L$ from mismatch alone. A 200 m mismatch over 1 km permits 37.5% extra grade. Reconcile datums and low-frequency trends before blending residuals. Match value and slope where erosion or deposition should give a continuous toe.

| Transition | Structural mechanism and control |
|---|---|
| Mountain to foothills | Follow the range axis and descending spur network. Reduce crest height and widen lower concave slopes. Leave saddles between spurs. |
| Foothills to rolling plain | Shorten and bury spurs under variable fan and colluvial thickness. Preserve runoff paths across fan toes. |
| Plateau to escarpment | Intersect a resistant cap with the eroded surface. Offset successive benches along dip, vary retreat by joint spacing and retain a gentler backslope. |
| Rock to sediment | Fade exposure using cover depth. Partially bury blocks while maintaining the underlying geological contact. |
| Coastal cliff to beach | Share the offshore and inland structural frame. Vary setback, platform, shelter, talus and sediment supply along the same coastline. |
| Valley to interfluve | Cut into the parent formation. Tie wall angle and ledges to lithology, then let fill, tributary fans and terraces grade into adjacent slopes. |

### Example material responses

Fractured resistant rock can support persistent narrow ribs, blocky shoulders and talus. Massive weathered granite can retain rounded domes and isolated residual blocks. Alternating sandstone and shale can make ledges above recessive slopes. Jointed basalt can preserve step faces and broad flow tops. Weak sediment with thick cover favors smooth convex divides and short erosional cuts where runoff concentrates.

**Assumption.** These are candidate responses, not fixed mappings from rock name to shape. Use continuous resistance, cohesion, dip, age, moisture, fracture spacing and transport history. Reuse the same contact coordinates for visible strata, geometry and material shading.

## 21. Ground geometry from one metre to one kilometre

**Recommendation.** Decide whether a feature belongs in geometry by testing its effect on traversal, silhouettes, water and occlusion. Procedural displacement becomes real geometry only when a sufficiently dense surface evaluates it. Pixel normals cannot make a rock block a path or a hollow hold water.

| Feature size | Primary representation | Ground experience |
|---|---|---|
| 250–1,000 m | Persistent height controls, terrain profiles and regional residuals | Spur sequences, offset hilltops, broad convex shoulders, ravines and views into the next basin |
| 30–250 m | Filtered height displacement plus sparse feature curves | Colluvial toes, shallow channels, rock benches, abandoned surfaces and fan lobes |
| 10–30 m | Resolved height geometry where supported, finer patches at sharp breaks | Low swales, broad hummocks, slabs, gullies and steps |
| 1–10 m | Selective refined mesh, intersecting rock meshes or compact implicit shapes | Joint blocks, eroded lips, small depressions, protrusions and walkable ledges |
| Below 1 m | Filtered material and normal variation by default. Local geometry for salient stones, obstacles and contact edges. | Fractures, weathering grains, soil crust, loose stones and small shadows |

These are initial physical scales, not fixed distance switches. A near-observer 1 km field of view can contain features from every row. At 2.586 m nominal spacing, a 10 m wavelength gets fewer than four samples. A 1 m block needs its own support. Refine by estimated projected shape error and interaction requirements.

### Preserve quiet ground deliberately

Maintain a map of surface origin. Fresh lake mud, a playa, young floodplain fill or sheltered sand may have exceptionally small residuals. Preserve some wide uninterrupted areas. On an old lowland surface use buried scarps, scattered exposures, abandoned drainage and uneven sediment cover to break long planar stretches. Avoid spawning a mandatory bump in every cell.

For an initial experiment, compare 8–32 m detrended residual distributions in matched exposed, covered and protected sites. Introduce correlated patches of relief between the current millimetre-scale and older centimetre-scale controls. Measure tail slopes, obstacle heights and local drainage. Choose the smallest change that creates recognizable forms without losing smooth traversable corridors. The observed legacy residual is a reference for scale, not a global target.

## 22. Bedrock exposure and three-dimensional features

**Proposed model.** Distinguish the rock surface $z_r$ from a mobile cover thickness $T_s\ge0$. Use $z=z_r+T_s$ and exposure weight $e^{-T_s/T_*}$ for a material-dependent burial scale $T_*$. Keep a material-coordinate field for layer identity through erosion.

$$
\zeta(X)=n_b\cdot(X-X_0)-F(s,n)-D_f(s,n),
\qquad \varphi(X)=2\pi\int_0^{\zeta(X)}\frac{du}{t_b(u)} .
$$

Here $X$ is a 3D position in a stable local frame, $n_b$ the bedding normal, $F$ folding, $D_f$ fault offset and $t_b$ positive bed thickness. Evaluate layer resistance from $\varphi$, allowing varying thickness and breaks in continuity. Project intersecting joint sets into the same frame. Use distance from contacts, weathering age and rock cover to select exposed blocks. Suppress unsupported loose material on steep walls or redistribute it to a toe.

```text
      cap layer ─────────┐        sparse overhang geometry
        softer bed ───┐  └──┐
                      └─────┘
  radial bed  . . . . . . . . \___ talus ___ covered floor
     layer identity continues beneath sediment and cut faces
```

*Figure 4. A single radial height is insufficient at an undercut. Most ground can still use the standard elevation provider.*

### Representation boundary

Use the height field for the drainage-supporting ground and ordinary walkable slopes. Place compact local meshes or implicit solids at exceptional discontinuities. Clip the underlying skin where a negative shape removes it. Give gameplay collision and occlusion the same surface IDs and transforms. Define whether a large protrusion forms a dam or only adds cover. In the first case, insert a sill before routing.

[Paris et al.](https://pubs.cs.uct.ac.za/id/eprint/1339/) demonstrate sparse implicit 3D terrain features. The existing GPU point terrain consumes height patches. A genuinely multi-valued surface would need an additional compatible intersection or mesh path. Begin with positive outcrops and verified collision. Defer arches and undercuts until removal, seams, picking and shadow behavior are specified.

## 23. Erosion, weathering and sediment

**Proposed model.** Use an analytic first estimate outside important drainage corridors. Let $Q$ be formative discharge or an explicitly normalized area-runoff proxy, $S$ positive downslope grade, $K_e$ erodibility and $\omega_c$ a material threshold. A bounded rock-incision estimate over exposure time $\Delta t$ is

$$
E_b=K_e[Q^m S^n-\omega_c]_+,\qquad
\Delta z_{\rm cut}=-\min(E_b\Delta t,d_{\rm available}).
$$

Apply a cross-section along a routed thalweg and taper to the parent slope. This can suggest valley dimensions and identify sills worth resurveying. It cannot itself establish channel capture, sediment closure or a new spill path. [Stream-power modeling](https://esurf.copernicus.org/articles/9/937/2021/) distinguishes detachment from transport capacity.

### Finite regional evolution

Model weathering into mobile cover by $W=W_0 e^{-T_s/T_w}$ as a first hypothesis. Let $\rho_r,\rho_s$ denote bulk densities and $\mathbf q_s$ sediment volume flux per unit width. For rock uplift rate $U_t$ and external net delivery $D_{\rm ext}$ in cover-depth units,

$$
\partial_t z_r=U_t-W-E_b,\qquad
\partial_t T_s=\frac{\rho_r}{\rho_s}W-\nabla\cdot\mathbf q_s+D_{\rm ext}.
$$

Route detached bedrock separately through the sediment network, returning deposited fractions through $D_{\rm ext}$ exactly once. Alternatively include them in a conservative finite-volume source. Limit removal to available material. Store lake retention and marine export.

For gentle covered slopes use $\mathbf q_s=-K_d\nabla z$. Near a critical slope $S_c$, consider a capped [nonlinear diffusion law](https://geomorphology.sese.asu.edu/Papers/Roering_etal_NonlinearTransportHillslopes_1999.pdf),

$$
\mathbf q_s=\frac{-K_d\nabla z}{\max(\epsilon,1-(|\nabla z|/S_c)^2)} .
$$

Handle supercritical failures with a separate bounded redistribution rule. On a uniform square grid the explicit linear five-point step needs $\Delta t\le\Delta x^2/(4K_d)$. Variable geometry and nonlinear flux require local stability bounds or implicit stepping. Smoothing every substrate equally would erase scarps and overfill dry hollows.

## 24. Contract with planetary hydrology

The [unified hydrology assessment](planetary-hydrology-architecture.md) recommends a drainage and storage hierarchy with conservative exchanges. Terrain must expose stable elevations, cross-edge sills, lithology and sediment for that hierarchy before any camera-dependent detail is selected.

| Geological initial condition | Subsequent evolution or balance |
|---|---|
| Uplifted divides, inherited valleys and structural lows | Determine receivers and watershed capture. Correct divides after significant incision. |
| Fault basins, closed depressions, saddle elevations | Compute storage curves, leakage, overflow, drawdown and sediment infill. Preserve dry pans. |
| Weak formations and resistant caprock | Incise channels, form gorges, retain knickpoints and locate plunge pools from energy and downstream controls. |
| Permeability contrasts, joints and low gradients | Route recharge, allow spring emergence and diagnose wetland saturation. Low elevation alone is insufficient. |
| Sediment sources, coastal accommodation and rock platforms | Sort, transport and deposit sediment, adjust floodplain levels and advance delta fronts. |

### Which surface can redirect water?

```text
 Geological bed + consequential local barriers
                      ↓
       receivers, depression tree and spill survey
                      ↓
      water and sediment budgets → evolved ground
                      ↑                  │
                      └─ changed saddles ┘
                      ↓ stable
      protected bed → render detail and interaction
```

*Figure 5. Reroute only where the new bed changes hydraulic decisions. A camera tile must never select the watershed outlet.*

**Recommendation.** Establish a reference hydraulic footprint with adaptive surveys of narrow controls. For competing paths whose highest sills differ by $\Delta H$, a uniform elevation perturbation bounded by $\epsilon$ leaves their order intact if $2\epsilon<\Delta H$, assuming fixed candidate paths. This follows because each path maximum moves by at most $\epsilon$. It does not certify local flow directions or exclude new ponds.

Include meaningful gullies and obstructing rocks before the final solve. Restrict subsequent residuals near divides, shorelines and channel beds. Send uncertain sites back to refinement. Never use shaded normals to route water. Keep geological discontinuities through profile fitting, then derive waterfalls from routed flow and a credible drop. The existing [pilot](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/evolution.rs#L284) supplies surveyed profile constraints. Its fixed-graph sediment iteration is not a complete landscape solver.

## 25. Runtime cost and hierarchical delivery

**Measured.** Single-thread CPU probe, AMD Ryzen 7 5700X, Rust 1.97.1, optimized release library. Use offsets from −496 to +496 m in steps of 16 m on all 512 seed-42 tracks, including mixed marine tracks. This gives 32,256 ordered queries per pass. Accumulate and print checksums. The medians below use five passes after the first. They describe warm local access with no hydrology, graphics, mesh construction, preparation or I/O.

| Public query at 2.6 m | Median µs per point | Approximate cost for 441 points |
|---|---:|---:|
| Default terrain | 2.134 | 0.94 ms |
| Ridge profile terrain | 1.425 | 0.63 ms |
| Geology | 1.549 | 0.68 ms |
| Default terrain plus normal | 10.318 | 4.55 ms |

The [tile builder](../../crates/world-terrain/src/orbital_geography.rs#L287) samples terrain, normals and geology. A simple sum gives about 5.23 ms of serial CPU work per comparable tile before overhead. It is not a measured frame time. Up to four extra terrain evaluations per normal dominate this mix. Profile performance varies with ridge candidate density.

### First optimization priorities

1. Reuse shared terrain and geological controls. Sample expensive geology sparsely for support parameters, then refine only at contacts. Cache immutable blocks with halos.
2. Differentiate analytic profiles and smooth noise directly. For a tile-normal alternative, 23 by 23 height samples with a one-cell halo require 529 evaluations instead of up to 2,205. This changes the derivative scale. Verify accuracy at folds and shared edges.
3. Keep the existing [balanced quadtree and edge ownership](../../crates/world-terrain/src/orbital_geography/lod.rs#L316). Use conservative local residual bounds in projected error, alongside distance and steepness. Stitch normals and geometry using the same owner.
4. Preserve CPU double-precision directions and tile-local GPU offsets. Upload compact controls or residual tiles. GPU evaluation suits bounded kernels and material filtering. Keep global routing, sparse searches with unbounded loops and erosion outside frame execution.

**Constraint.** A direct GPU translation of 64-bit hashes and double-precision coordinates is not automatically equivalent. Use shared quantized pages or a separately tested integer contract. Admit visual-only differences only where collision, water and placement cannot change.

## 26. Planetary budgets and deterministic refinement

**Derived estimates.** With $R=3{,}389{,}501.1$ m, surface area is about $1.4437\times10^{14}$ m². A uniform raster of spacing $d$ requires approximately $4\pi R^2/d^2$ cells. A budget of four bytes per height excludes materials, normals, topology and cache overhead.

| Nominal spacing | Whole-sphere cells | One 32-bit height |
|---|---:|---:|
| 3 km | 16.04 million | 61.2 MiB |
| 210 m | 3.27 billion | 12.2 GiB |
| 30 m | 160.4 billion | 598 GiB |
| 2.6 m | 21.36 trillion | 77.7 TiB |
| 1 m | 144.37 trillion | 525 TiB |

One [48-byte vertex payload](../../vendor/igor-renderer/src/terrain.rs#L8) for 441 vertices across 1,200 leaves costs 24.2 MiB. Two native payloads cost about 48.5 MiB before stitched copies, GPU copies, metadata, optional diagnostics, internal nodes and [retired groups](../../crates/world-terrain/src/orbital_geography.rs#L462). A 256² page at eight bytes per cell is 512 KiB before borders and mip levels. A proposed 128-page working set is 64 MiB before those additions.

### Cost model

For $N$ coarse cells, $F$ refined cells, $I$ bounded evolution steps and $P$ spatial references, a binary-heap flood is $O(N\log N)$, bounded local operators cost $O(IF)$ and sorted page construction $O(P\log P)$. Include rerouting costs after changed sills. Avoid solving every basin at every iteration.

A point with $B$ active bands and $k$ overlapping structural primitives costs approximately $O(B+k)$ after indexed lookup, or $O(B+k^2)$ with the current ridge pair corrections. Each live lattice band hashes eight corners. Uncached [province selection](../../vendor/igor-renderer/src/planet_generation/geology.rs#L269) scans the province list. Record high-percentile latency and candidate density alongside mean query time.

**Recommendation.** Derive IDs from seed, parent, feature class and ordinal. Share controls across pages, store signed residuals relative to a stable parent, and reduce fluxes in deterministic order. Key caches by inputs, datum, solver versions and upstream boundary revisions. Publish consistent page groups. A camera request may select resolution but must not alter geology, stages or drainage.

## 27. Development sequence and decision gates

**Recommendation.** Introduce the structural and local changes independently. Preserve the current two modes as references until each proposed mechanism has a measurable effect.

### Phase 1 — Establish controls

Freeze the sampling protocol in Sections 11–15. Record separate metrics for grade, detrended residuals, direction, drainage, contact continuity and cost. Extend the existing filtered-band test to the full surface. Include ridge-centered transects alongside area-weighted sites. Reproduce current measurements before changing any coefficient.

### Phase 2 — Correct the regional height allocation

Retain geography, marine topology, geology and macrorelief. Replace the 58 km ridge and 9 km spur groups as independent primary mountain generators. Transfer justified mean relief into regional structure. Fit explicit crests, connected subsidiary spurs and broadened lower flanks. Compare the quiet-versus-active distribution, directional contrast and unintended lake changes before proceeding.

### Phase 3 — Restore local terrain character

Prototype one exposed bedrock family, one layered scarp and one sediment-covered lowland with a genuinely flat control. Use the existing small legacy scales as experiments. Replace generic hollows with inherited convergences and reserve a separate burial field. Validate ground displacement, normal response, crossings, collision and support on both sides of tile boundaries.

### Phase 4 — Integrate regional evolution

Exchange initial bed, material properties, depression geometry and cross-page controls with hydrology. Add erosion, weathering and mass-limited deposition in selected regional bakes. Re-evaluate outlet identity and sediment balance. Preserve traceable unresolved cases. Extend the coast’s shared land and seabed treatment to depositional regions.

### Phase 5 — Stream and validate exceptional detail

Publish sparse pages and derivative controls. Add positive rock geometry first, then evaluate the need for multi-valued solids. Measure cold and warm costs, streaming stalls, peak memory and tail latencies. Defer aesthetic approval until matched orbital, flight and walking reviews are authorized.

**Priority.** The first high-value comparison is a small matrix of structural allocation on or off and local ground treatment on or off. Hold the seed, slopes, climate inputs and observer paths fixed wherever the experiment permits. This separates better mountain placement from improved walking-scale shape.

## 28. Validation limits and reproducibility

**Acceptance strategy.** Keep measurements stratified. A single planet-wide roughness score would reward adding noise everywhere. Use relative improvement in deficient strata, preservation of quiet controls and bounded damage to topology, cost and stability.

| Test | What would falsify the proposed improvement |
|---|---|
| Structure and direction | Higher peaks without improved correspondence to belts, bedding, ridge curvature or connected spurs |
| Walking-scale shape | Larger gradients without more distinct detrended terrain forms, or loss of smooth paths and sediment surfaces |
| Frequency and filtering | Grid-aligned peaks, broken phase, normal reversal, excessive child-parent displacement or discontinuity at a face edge |
| Geological contacts | Every rock boundary creates a scarp, or visible strata fail to follow the same surfaces through cuts |
| Hydrology | New accidental sinks, changing spill order at camera LOD, broken divides, unbalanced sediment or sealed outlets |
| Production cost | Average improvements hide worst-case candidate bursts, recurring uploads, cold page stalls or collision divergence |

### How to repeat the measurements

Use the Section 2 revisions with the native [planet API](../../vendor/igor-renderer/src/planet_generation.rs#L469) and default geography. Record the eight half-spans, center envelope fields, geology at 16 m, the two modes and the footprint series 0, 1, 8, 32, 128, 512, 2,048 and 8,192 m. Use Section 11’s ordering, Section 14’s track selection and Section 15’s legacy masks. The legacy source blob is `b5a03f85913632c55dad3804af971fcb47cc8e65`. Linear quantiles use the fractional index $(n-1)p$. Probes are independent numerical diagnostics, not a committed benchmark suite.

The three seeds do not establish population confidence. Nearby samples overlap, the tangent stencil undersamples arbitrary directions and the interior criterion favors a saturated continental field. The camera footprint and vertex triangulation can hide additional detail. Profile and scheduling estimates exclude a full production workload. No rendered result or empirical match to terrestrial topography is claimed.

**Publication.** Maintain `docs/research/planetary-terrain-architecture.md` as the source for this PDF. Section numbers, equations, tables, diagrams and relative links are in the Markdown. The PDF pins code links to assessed commits. Preserve the baseline and record new measurements as a dated revision. Use Unicode math and a monospaced diagram font for subsequent editions.
