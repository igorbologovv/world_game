# Unified Planetary Terrain and Hydrology — Architectural Assessment and Development Strategy

**Engineering research report** · World Client / Colibri · 18 December 2026

**Decision proposed.** Establish a persistent planetary model of drainage, water storage and transport. Derive watercourses, standing water, wetland conditions and terrain deformation together. Prepare the expensive parts offline and publish a spatially indexed dataset for gameplay.

## 1. Decision and scope

**Recommendation.** Retain terrain-driven planetary routing, the earlier reservoir mathematics and the watershed pilot’s regional surveying techniques. Change which data survives preparation. Keep the terrain’s possible flow paths and storage basins, solve which connections carry water, then extract the channels and water surfaces visible at each scale.

This separates three questions that the river tree currently answers together. Where could water go? How much is available, and when? What geometry should a player encounter? A dry spillway, a submerged channel and a seasonally isolated pond illustrate why these answers can differ.

### Assessment baseline

Both checkouts were on `experiment/mountain-coasts`. The client’s recorded submodule pointer matches the renderer revision. The hashes identify the source reviewed before this report was committed.

| Repository | Full Git commit |
|---|---|
| `world-client` | `d0b2b09daed7d253d5251f06b35a7e1ea17fd101` |
| `vendor/igor-renderer` | `66613a377e6e48d355c3f93930e71c70a1d534d6` |

### How to read the evidence

| Label | Meaning in this report |
|---|---|
| Verified | Directly inspected source, constants, control flow or data structures at the revisions above. |
| Historical | Results reported in existing project documents. No independent reproduction in this review. |
| Model | Proposed equations and reduced physical approximations. Existing equivalents are identified separately. |
| Recommendation | A design or migration decision for review. |
| Estimate or assumption | Derived cost, suggested scale or hypothesis requiring future measurements. |

**Scope.** The primary subject is the native geography path. The earlier baked world supplies examples of consumer contracts. This review involved source inspection and mathematical reasoning only. No generator, application, visual test or performance benchmark was run.

**Pending investigation.** A mathematical comparison of terrain generation against `main` remains separate and incomplete. Section 20 specifies the experiment. No conclusion about branch-to-branch terrain change follows from the routing comparison.

## 2. Existing generation paths

**Verified.** The geography launcher enables hydrology by default and selects `RiverRouting::Skeleton`. Terrain routing is an experimental alternative. The watershed switch selects a separate regional implementation. The planet attaches either the ordinary river terrain or the watershed pilot, and can sample native terrain with both removed. See [launcher defaults](../../apps/world-client/src/ocean_planet.rs#L185), [build paths](../../apps/world-client/src/ocean_planet.rs#L341) and [planet composition](../../vendor/igor-renderer/src/planet_generation.rs#L269).

### Constructive river skeleton

```text
Continental geography  →  Coastline and upland potential
                                      ↓
  Tributaries   ←   Headward growth from selected mouths
       ↓
Geometric catchments  →  Climate discharge and profiles
                                      ↓
  Carving and filling  ←  Morphology and bend synthesis
```

*Figure 1. Default generation order. Climate supplies flow after the initial network has been placed.*

[River construction](../../vendor/igor-renderer/src/planet_generation/rivers.rs#L1) uses coast distance and seeded upland potential to guide headward competition. Geometric catchments assign runoff samples to stations. The resulting hierarchy gives precise junctions, controlled spacing, branching and connectivity. A trunk can nevertheless cross a topographic divide because the placement objective does not enforce the native bed. Terrain fitting must absorb that discrepancy.

### Terrain-driven alternative

[Terrain routing](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L1) samples a six-face equiangular grid, floods inland from coastal outlets, routes over flats and accumulates climate runoff. It identifies open lakes, closed lakes and dry pans, lowers some outlets, handles nested depressions and snaps channel paths toward finer valleys. It uses three lake-balance passes at most and limits nested processing to three levels. Its base channel threshold is 400 km² of runoff-weighted area before density scaling. These are configuration choices, not universal physical constants.

Both routes pass through the [same skeleton interface](../../vendor/igor-renderer/src/planet_generation/rivers.rs#L513). Terrain routing replaces station catchment assignments and supplies a surveyed profile. After climate routing, the builder [retains lake data and discards most drainage grids](../../vendor/igor-renderer/src/planet_generation/rivers.rs#L548). Thus the detailed provenance of surface flow is unavailable to later consumers. New sources, seasonal outlets, flood connections and secondary drainage would have to reconstruct it.

**Recommendation.** Keep compact catchment ownership, spill dependencies and aggregate transfers. Retire temporary preparation arrays only after emitting that persistent topology.

## 3. Reusable subsystems and their limitations

**Verified.** Several useful mechanisms live outside the default skeleton. The integration problem is deciding which component owns a physical quantity and when that quantity is final.

| Component | Existing capability | Limitation for a unified system |
|---|---|---|
| [Hydrology foundation](../../vendor/igor-renderer/src/planet_generation/hydrology.rs#L310) | Spherical areas, feasible profiles and reservoir transfers | Separate latitude/longitude grid and proxy climatology |
| [Depression analysis](../../vendor/igor-renderer/src/planet_generation/hydrology/depressions.rs#L7) | Join tree with floors, parents, birth levels and directed spill edges | No common persistent interface with terrain routing |
| [Reservoirs](../../vendor/igor-renderer/src/planet_generation/hydrology/lakes.rs#L43) | Clipped footprints, area, volume, dry, terminal, overflowing and blocked states | Steady balance on a separate graph |
| [Land climate](../../vendor/igor-renderer/src/planet_generation/climate/water.rs#L19) | Monthly snow, soil, evapotranspiration, groundwater storage and runoff | Local recession does not resolve lateral groundwater paths |
| [River hydraulics](../../vendor/igor-renderer/src/planet_generation/rivers/hydrology.rs#L228) | Monthly flow, bankfull geometry, permanence, losses and erosion potential | Fixed river hierarchy precedes water accounting |
| [River terrain](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L281) | Surveyed cross-sections, carving, fill and indexed point queries | Water sample represents a wetted river at mean stage |
| [Legacy world](../../crates/world-core/src/heights.rs#L214) | Depth, current, freshwater influence and local marsh pools | Separate baked data and local pool logic |

### Regional pilot

The [survey](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/survey.rs#L8) uses a 1,121 by 1,121 grid at 210 m spacing. It treats the marine boundary and survey edge separately, rechecks candidate saddles and selects a basin that closes inside the survey. The [pilot](../../vendor/igor-renderer/src/planet_generation/rivers/watershed.rs#L17) uses 22 m stations and 640 m spatial bins. It requires the default seed-42 multiscale geography and sea depth.

[Profile evolution](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/evolution.rs#L45) checks annual runoff at one mouth, combines contributing area, grade and discharge to select channels, then surveys confinement on each bank. Its optional 14 sediment and relaxation passes evolve profiles on a fixed receiver graph. [Source fitting](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/source.rs#L29) scores hollows, permeability contacts and fractures after bends and junctions are established.

**Recommendation.** Generalize the survey, bounded cut and fill, and bank fitting. Supply sources and outlet conditions from the shared balance. Revisit routing when terrain changes.

## 4. Historical measurements and interpretation

**Historical.** The renderer’s [terrain-routing experiment](../../vendor/igor-renderer/docs/river-routing-terrain.md#L111) reports seed 42, WFC morphology and 16 threads. Both columns refer to routing options in that experiment. The document supplies no basis for interpreting them as a comparison against `main`. A dash indicates a value absent from the source.

| Reported metric | Skeleton | Terrain routing |
|---|---:|---:|
| Mean incision below native floor | 247 m | 3.0 m |
| Median incision | — | 5.4 m |
| P90 incision | 1.6 km | 40 m |
| P99 / maximum incision | — | 201 / 629 m |
| Levee-held stations | 31.6% | 19.7% |
| Rivers / systems | 14,320 / — | 12,249 / 2,418 |
| Total valley length | — | 809,000 km |
| Network preparation | 53 s | 68 s |
| Launch to rivers ready | 92 s | 104 s |
| Frame time over recorded views | 7.1–12.6 ms | 6.9–15.5 ms |
| Peak application RSS | 1.93 GiB | 1.61 GiB |

Terrain routing reportedly spent 15 s on drainage and 43 s on bends. It found 25,030 open lakes, 3,169 closed lakes and 29,110 dry pans. The reported checks found no dry gaps or junction mismatches and conserved water at 9,831 junctions. Junction checks alone cannot establish closure of reservoir budgets.

### Failure modes in the same experiment

The [reported limitations](../../vendor/igor-renderer/docs/river-routing-terrain.md#L165) include 107 channel crossings, 343 clearance violations, 11 coastal crossings and lost divides in 0.5% of sampled pairs. Fine ridges led to 4,906 trimmed and 5,395 removed candidates. Lake area totaled 11.4 million km². The largest lakes occupied 190,000–810,000 km² at depths of 2.4–4.7 km. Some fine rims raised stages above coarse spill elevations.

The separate [watershed pilot record](../watershed-pilot.md) describes 368 km², a 50 km main stem, 48 courses and roughly 37 m³/s at the mouth, with a 46 m footprint for saddle verification.

**Interpretation.** The documented reduction in required incision justifies pursuing terrain constraints. The figures come from limited configurations. Recheck metric definitions, signed versus positive-only cuts, sampling weights and multiple seeds before setting acceptance thresholds.

## 5. Alternative generation orders

**Assessment.** A drainage basin is a contributing area. A depression is terrain capable of storing water behind a sill. Saturation describes occupied pore space. A lake requires a connected flooded footprint and sufficient retained water. A river is concentrated transport. A wetland describes persistent or recurring hydrological conditions. These distinctions determine which inputs each generator needs.

| Generation order | Useful property | Main failure mode | Appropriate role |
|---|---|---|---|
| River-first | Direct control of trunks, clearances and spacing | Excavation across divides, artificial catchments and fixed outlets | Optional corridor proposals |
| Depression-first | Identifies storage and lake chains before channels | Misses through-draining slopes and perched wetlands | Mandatory terrain analysis |
| Terrain-first, one pass | Broad catchments follow topography | Sampling errors and procedural pits become permanent routing decisions | Initial graph |
| Fully coupled hydraulics | Resolves time-dependent exchange and backwater | Fine global mesh and time steps multiply cost | Selected offline studies |
| Bounded coupled evolution | Storage, transport and relief can correct each other | Repeated routing and possible oscillation | Recommended preparation pipeline |

### Two counterexamples

```text
     Mountain ridge                       Inland basin
      /          \                      runoff   inflow
  seepage       runoff                      \     /
     ↓             ↓                         Lake → evaporation
   stream  →   tributary                      ┊
                   ↓                     dry spillway
              river → ocean              no export
```

*Figure 2. A continuously draining slope needs no intermediate lake. A depression with an available spill route can retain all incoming flow.*

A wet plateau provides a third case. Low conductivity, shallow storage and frequent precipitation can maintain saturated organic ground without an open-water surface. A line connecting depressions would miss it.

**Recommendation.** Analyze possible motion and storage together. Infer active connections from forcing, hydraulic controls and available water. Extract named rivers, lake footprints and ecological conditions after solving that balance. Retain the constructive generator as a source of preferred trunk corridors where controlled geographic composition matters. Reject or reprice proposals that exceed the available incision, cross protected divides or violate water conservation.

## 6. Coupled preparation order

**Recommendation.** Use two parallel analyses of the same initial landscape, followed by bounded feedback. Freeze the final result before producing runtime geometry.

```text
          Geological structure and continental geography
                                  ↓
                     Native multiscale terrain
                        /                   \
    Climate and water supply          Slopes, basins and sills
                        \                   /
                       Potential drainage graph  ←─────────┐
                                  ↓                       │
                   Surface and groundwater balance        │
                                  ↓                       │
                   Reservoir stages and spill paths       │
                                  ↓                       │
                   Channels and wetland candidates        │
                                  ↓                       │
                    Erosion and sediment transport        │
                                  ↓                       │
                         Updated terrain ── changed routes ┘
                                  ↓ stable
                   Regional surveys and local fitting
                                  ↓
                     Seasonal hydraulic solutions
                                  ↓
                 Immutable dataset, spatial index and cache
```

*Figure 3. Preparation cycle. Fine surveys that overturn a major saddle must also return to the routing analysis before publication.*

### What remains authoritative

Preserve geological provinces, continental structure, the planetary datum and large-scale uplift. Allow drainage-scale geometry to evolve. The [geology sampler](../../vendor/igor-renderer/src/planet_generation/geology.rs#L150) supplies structural orientation, bedding and fractures. [Rock properties](../../vendor/igor-renderer/src/planet_generation/geology/rock.rs#L36) include resistance, cohesion, relative permeability, layer thickness, anisotropy and grain size.

A deep continental depression may be an intended inland sea or a consequence of how disconnected lowlands receive seabed relief. Establish explicit policies for basin formation, sediment infill and long-term drainage. Automatically filling every lowland or cutting every sill would hide that distinction.

### Feedback and stopping conditions

An outlet can incise, reducing lake storage. A breach can capture neighboring runoff. Deposited sediment can raise a floodplain or create a new coastal branch. Re-evaluate the affected basins when changes exceed survey uncertainty or cross a connectivity threshold. Track outlet identity, storage, discharge and terrain residuals. Use under-relaxation, separate opening and closing tolerances and a deterministic iteration cap. Record unresolved basins when the cap is reached.

## 7. Terrain gradients and storage hierarchy

**Model.** Use a common surface triangulation, shared face-edge ownership and deterministic tie-breaking on flats. Measure lengths on the sphere and retain each cell’s spherical area. On a descending edge from cell $i$ to $j$ of length $\ell_{ij}$, the local grade is

$$
S_{ij}=\frac{z_i-z_j}{\ell_{ij}}.
$$

Steepest descent is adequate for concentrated drainage. In diffuse areas, partition runoff among feasible downhill neighbors with nonnegative weights summing to one. Use an acyclic ordering on flats. A single chosen diagonal per quad avoids two independently crossing diagonal connections.

### Escape elevation

For bed elevation $z$, ocean boundary $O$ and paths $\pi$ over the terrain graph, compute the minimum escape elevation and potential depression depth.

$$
F(x)=\min_{\pi:x\to O}\ \max_{y\in\pi}z(y),
\qquad D(x)=\max(0,F(x)-z(x)).
$$

A priority flood from the authoritative marine boundary solves the minimax path problem. Record finer surveyed edge sills when endpoints alone underestimate a barrier. The escape surface describes possible routing. It neither excavates the ground nor determines the amount of standing water.

### Nested depressions

```text
                           Ocean
                             ↑  outer spill • 240 m
                     Compound reservoir
                        /          \
            sill • 180 m            sill • 210 m
                Basin A                Basin B
                /     \
           Pond A1   Pond A2
```

*Figure 4. Illustrative hierarchy, with elevations above mean sea level. Parent membership expresses possible merging. Actual flow directions depend on stage.*

Store the floor, birth elevation, connecting edge, spill elevation, parent and contributing area for each component. A join tree records which pools connect before the outer escape level is reached. Preserve child storage during filling and split it consistently during drawdown. Nested volume must be counted once.

[Barnes et al., Fill–Spill–Merge](https://esurf.copernicus.org/articles/9/105/2021/index.html) provide an algorithmic foundation for hierarchical redistribution. The existing [depression join tree](../../vendor/igor-renderer/src/planet_generation/hydrology/depressions.rs#L7) supplies analogous topology. Seasonal exchange, leakage and falling stages require additional balance rules.

## 8. Climate forcing and terrestrial water balance

**Verified.** The default [climate configuration](../../vendor/igor-renderer/src/planet_generation/climate.rs#L153) has 128 cells per cube-face edge and twelve climatological months. [Land water components](../../vendor/igor-renderer/src/planet_generation/climate.rs#L998) separate quickflow, baseflow and ice discharge. Snowmelt is already included in quickflow. The [river routing model](../../vendor/igor-renderer/src/planet_generation/rivers/hydrology.rs#L10) carries solid ice separately to melt or delivery to the ocean and accounts for channel evaporation and transmission losses.

### Governing budget

**Model.** For a land column without incoming lateral flow, let $S$ collect soil water, snow and groundwater storage as equivalent water depth. Let $P$ denote precipitation and $E$ actual evapotranspiration. Surface and subsurface exports $Q_s,Q_g$ here have units of depth per time. Include solid export separately where the snow or ice inventory requires it.

$$
\frac{dS}{dt}=P-E-Q_s-Q_g .
$$

Convert the local liquid runoff rates $R_{s,i},R_{g,i}$ in m/s into a discharge $q_i$ in m³/s using true cell area $A_i$. With active routing fractions $w_{ji}$, a steady transport step before channel losses is

$$
q_i=A_i(R_{s,i}+R_{g,i}),\qquad
Q_i=q_i+\sum_{j\to i} w_{ji}Q_j .
$$

Use consistent units when converting climate totals. One millimetre per day over one square kilometre supplies $1000/86400\approx0.01157$ m³/s. Preserve month duration in all volume integrations.

### Conservative downscaling

**Recommendation.** Redistribute coarse forcing among finer cells according to elevation, exposure, slope and geology. Normalize each component to preserve the coarse cell’s integrated supply over land. Use conservative overlap weights at cube seams and mixed coastal cells. Revisit climate inputs if major basin filling materially changes regional elevation or water coverage.

Do not remove the same infiltration or atmospheric demand twice. If a groundwater model redistributes baseflow to springs, debit the original allocation. If it replaces the climate bucket’s recession, feed it recharge and omit that bucket’s baseflow. When a cell floods, substitute the open-water budget for the flooded fraction of its terrestrial contribution. Count a losing reach as recharge where water is retained locally, or as an explicit deep export where it leaves the modeled system.

## 9. Shared fields and transport graph

**Model.** Combine spatial fields, a directed graph and elevation-dependent reservoirs. Let $x$ denote a planet-fixed surface direction and $t$ a seasonal time. Use metres relative to mean sea level. The [configured radius](../../vendor/igor-renderer/src/planet_generation.rs#L40) is 3,389,501.1 m, including the 1.1 m datum offset.

$$
z(x)=z_0(x)+\Delta z(x),\qquad h(x,t)=\max(0,\eta(x,t)-z(x)).
$$

Here $z_0$ is native terrain, $\Delta z$ the net hydrological displacement, $\eta$ the water elevation and $h$ the depth. Evaluate depth only within a connected wetted footprint. A ridge can separate a dry valley from an adjacent lake at the same elevation.

| Other fields | Physical meaning |
|---|---|
| $K(x),R(x)$ | Effective hydraulic conductivity and mechanical erosion resistance |
| $H_g(x,t),\theta(x,t)$ | Groundwater head and soil saturation |
| $\mathbf{u}(x,t),p_f(x)$ | Velocity vector and inundation frequency |

### Connectivity

The [current river record](../../vendor/igor-renderer/src/planet_generation/rivers.rs#L301) has `parent: Option<RiverId>`. Tributaries converge naturally in this tree. Splitting, rejoining and multiple active outlets require explicit adjacency.

```text
Diffuse source ─┐
                ├→ Stream → Lake A → Spillway ─┐
Spring ─────────┘                              ├→ River ↔ Floodplain
Tributary ─────────────────────────────────────┘    ↓
                                             Distributary
                                             /    │     \
                                        Mouth A Mouth B Mouth C
                                             \    │     /
                                                 Ocean
```

*Figure 5. A possible transport graph. The floodplain stores water and can return it on recession.*

**Recommendation.** Give sources, junctions, storage bodies, spill controls, groundwater exchanges, splits, marine outlets and terminal sinks stable identities. Edges carry direction, discharge, travel time, resistance, geometry, sediment flux and activation conditions. Derive named river trees for presentation. Use a directed acyclic graph for ordinary gravity flow and condense mutually interacting storage or backwater regions into locally solved components. This bounds the areas that need a coupled solver.

## 10. Reservoir geometry and transfers

**Model.** At stage $H$, let $\Omega(H)$ be the connected flooded part of a reservoir. Its area and storage define a hypsometric curve.

$$
A(H)=\int_{\Omega(H)}dA,\qquad V(H)=\int_{\Omega(H)}(H-z(x))\,dA,
\qquad \frac{dV}{dH}=A(H).
$$

Precompute monotone piecewise curves with breakpoints at controlling saddles. Invert volume to stage by interval lookup. Evaluate the derivative between topology changes. Use the same clipped terrain for the shoreline and volume integration.

$$
\frac{dV}{dt}=\sum Q_{\mathrm{in}}-\sum Q_{\mathrm{out}}+(P-E)A(H)
+Q_{\mathrm{groundwater}}-Q_{\mathrm{seepage}} .
$$

Treat $P,E$ as area-averaged open-water rates and groundwater inflow and seepage as disjoint transfers. For each free outlet of width $b$ with sill elevation $H_s$, approximate overflow by

$$
Q_{\mathrm{out}}=C_w b[H-H_s]_+^{3/2},\qquad [a]_+=\max(0,a).
$$

$C_w$ includes gravity and discharge coefficient. Submerged outlets require downstream-stage correction. Solve the storage budget over repeated seasonal cycles, with explicit dry, terminal, overflowing and obstructed states. A blocked positive residual requires storage change or a revised path. A sill alone cannot dispose of water.

### Verified accounting gap

[Lake balance](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L1241) uses the open-water deficit to determine closure and level. The [routing passes](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L562) and [final accumulation](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L704) forward gross runoff through open receivers. The [subsequent monthly route](../../vendor/igor-renderer/src/planet_generation/rivers.rs#L568) receives no explicit net reservoir transfer. Its channel losses cannot guarantee the missing lake budget.

| Illustrative steady state, m³/s | Lake A | Lake B |
|---|---:|---:|
| Incoming flow | 100 | 60 |
| Net reservoir loss | 40 | 35 |
| Downstream flow | 60 | 25 |

**Recommendation.** With no intervening runoff, both reservoirs together export 25 m³/s. Forwarding 100 would overstate the result fourfold. Reuse the [earlier balance validation](../../vendor/igor-renderer/src/planet_generation/hydrology/lakes.rs#L943) for replaced runoff, direct rain, losses and explicit transfers. Rebalance after [outlet-driven stage changes](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L1740).

## 11. Groundwater, springs and headwaters

**Verified.** [Climate geography](../../vendor/igor-renderer/src/planet_generation/climate/surface.rs#L93) maps relative permeability $k$ to a baseflow fraction of $0.15+0.6k$ and recession time of $1.5+10k$ months. The [water bucket](../../vendor/igor-renderer/src/planet_generation/climate/water.rs#L171) releases a fraction of stored groundwater each step. This models seasonal persistence but does not establish a lateral path to a particular spring.

### Reduced regional groundwater model

**Model.** Use one or two effective storage layers instead of resolving a three-dimensional aquifer. For specific yield $S_y$, hydraulic head $H_g$, effective conductivity $K$ and saturated thickness $b$, a local approximation is

$$
S_y\frac{\partial H_g}{\partial t}=
\nabla\cdot(T\nabla H_g)+R_g-D_g-E_g,\qquad T=Kb .
$$

Here $T$ is transmissivity, $R_g$ recharge, $D_g$ discharge and $E_g$ groundwater-supported evapotranspiration. All three source terms are equivalent depth per time. Compute exchanges over shared cell edges with equal and opposite fluxes. Fracture orientation can guide anisotropy. Cap discharge by available storage and distinguish deep leakage from transfers to surface water.

**Assumption.** Relative permeability requires calibration to conductivity in m/s. Fracture connectivity, layer thickness, specific yield and boundary heads are uncertain. A perched layer over low-conductivity material may require a separate store.

| Scale | Proposed approximation | Output |
|---|---|---|
| Global | Existing climate buckets | Broad supply and recession |
| Regional | Neighbor exchange and storage | Valley saturation and head gradients |
| Local | Contact geology and refined head | Seepage faces and small sources |

### Emergence before channel selection

Springs commonly occur where groundwater intersects the surface, as described by the [USGS](https://pubs.usgs.gov/circ/circ1186/html/gw_effect.html). For effective outlet conductance $C_s$ in m²/s, use

$$
Q_{\mathrm{spring}}=C_s[H_g-z]_+ .
$$

Use the pilot’s hollow convergence, fractures, slope breaks and permeability contrasts to nominate sites before extracting channels. Debit spring flow from the supplying store. A concentrated contact can sustain a perennial stream with little surface catchment. Distributed emergence can feed a broad seepage apron, multiple headwaters or a saturated hillside without a visible channel.

## 12. Wetlands and soil saturation

**Model.** Groundwater depth, saturation duration and surface inundation are separate properties. Let $\mathcal{T}$ be the observation interval, $\theta_c$ the saturation threshold and $h_c$ the minimum inundation depth.

$$
d_g=z-H_g,\qquad
p_{\mathrm{wet}}=\frac{1}{\mathcal{T}}\int_0^{\mathcal{T}}
\mathbf{1}_{\theta>\theta_c}\,dt,\qquad
p_{\mathrm{flood}}=\frac{1}{\mathcal{T}}\int_0^{\mathcal{T}}
\mathbf{1}_{h>h_c}\,dt .
$$

The indicator is one while its condition holds. Positive $d_g$ means the head lies beneath the ground. Soil may remain saturated even when $h=0$. Approximate duration using time-weighted states, refining intervals where thresholds are crossed. Preserve season of occurrence, longest continuous wet period, maximum depth and fractions supplied by precipitation, groundwater and overbank flow.

### Candidate habitats

| Environment | Proposed diagnostic evidence |
|---|---|
| Marsh | Frequent shallow water and sustained root-zone saturation supporting emergent vegetation |
| Bog | Poor drainage, dominant precipitation supply and conditions for persistent organic accumulation |
| Fen | Sustained groundwater supply and shallow head |
| Swamp | Flooded or saturated ground with suitable woody vegetation |
| Wet meadow | Seasonal shallow groundwater with shorter inundation |
| Floodplain | Reach-connected overflow and subsequent drainage or retained storage |
| Seasonal pond | Positive connected storage during only part of the year |
| Saturated hillside | Convergent seepage without a substantial open-water footprint |

**Recommendation.** Derive continuous conditions first. Allow vegetation and soil models to consume those conditions independently of whether a water mesh is visible. The same location may be floodplain terrain, saturated soil and a flowing side channel during different parts of a year.

The [EPA wetland classification](https://www.epa.gov/wetlands/classification-and-types-wetlands) distinguishes water sources, hydrodynamics and vegetation. Treat the table as environmental suitability guidance. Hydrology alone cannot establish peat formation, chemistry or vegetation history. A future ecosystem model should decide whether a rain-fed site develops into a bog.

**Validation needed.** Calibrate capillary effects, soil depth, hydraulic thresholds and minimum persistence against regional cases. Include isolated elevated wetlands in the sampling plan. Refining only beside known rivers would systematically exclude them.

## 13. Channel initiation and hydraulic geometry

**Model.** Identify channels from available discharge, concentration and the substrate’s resistance to erosion. A proposed threshold is

$$
Q^m S^n>\tau_c(x).
$$

$Q$ is effective discharge, $S$ downhill grade and $\tau_c$ a material-dependent threshold with units matched to the chosen exponents. Soil cover, vegetation, cohesion and fractures can change it. Use formative discharge to shape the bed and seasonal discharge to determine present flow. A dry channel can remain in the terrain. Separate the physical initiation criterion from the renderer’s minimum visible width.

This allows a steep humid slope to initiate a small stream, a permeable reach to lose flow and a spring to sustain a stream with limited upslope area. The [pilot’s selection logic](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/evolution.rs#L84) already combines area, grade and discharge.

### Cross-sectional representation

Let $s$ measure downstream distance and $n$ signed transverse offset. Store a centerline bed $z_c$ and an asymmetric bank and bed profile $f$. At local water elevation $\eta$,

$$
z_b(s,n)=z_c(s)+f(s,n),\qquad
h(s,n,t)=\max(0,\eta(s,t)-z_b(s,n)).
$$

Integrate over the connected wetted section. Mean velocity follows continuity when the section is wet.

$$
A_c(s,t)=\int h(s,n,t)\,dn,\qquad u=\frac{Q}{A_c}.
$$

In an ordinary approximately uniform reach, estimate conveyance with Manning’s relation in SI units.

$$
Q=\frac{1}{n_M}A_cR_h^{2/3}S_f^{1/2},\qquad
R_h=\frac{A_c}{P_w}.
$$

$n_M$ is roughness, $P_w$ wetted perimeter and $S_f$ energy loss per length. Bed grade is an inadequate proxy near a downstream lake, a confluence or an estuary. Use a downstream control and an offline backwater calculation where necessary. See the [HEC-RAS hydraulic reference](https://www.hec.usace.army.mil/software/hec-ras/documentation/HEC-RAS%20Hydraulic%20Reference%20Manual-v6.4.1.pdf).

**Recommendation.** Retain [station discharge and ratings](../../vendor/igor-renderer/src/planet_generation/rivers/hydrology.rs#L274), but evaluate them against the final reconciled bed. Fit shared junction elevations, precompute stage-dependent widths and cross-sectional areas, and specify zero velocity for a dry section. Carry tangent direction separately so consumers can recover a velocity vector.

## 14. Rapids, cascades and waterfalls

**Verified.** The skeleton grades longitudinal profiles. [Terrain routing](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L873) removes the ordinary upper grade cap so steep surveyed slopes can survive. Isotonic fitting, relaxation and a monotonically falling bed can still smooth a lip or suppress a plunge pool’s recovery. A persistent step needs explicit profile support.

### Geological mechanism

```text
     upstream flow →→→→→→→ lip
  ════════════════════════╗       ↘
     resistant caprock    ║        ↓   detached flow
  ────────────────────────┘        ↓
        weaker rock       │        ↓        downstream
                          └───\________/──────────→
                               plunge pool
```

*Figure 6. Differential erosion can preserve a knickpoint at a contact. The falling sheet and the receiving pool have different geometry.*

**Model.** Vary effective erodibility $K_e$ with lithology, fractures and bedding. A stream-power approximation and a local regime indicator are

$$
E=K_e(x)Q^mS^n,\qquad Fr=\frac{u}{\sqrt{gD_h}}.
$$

$E$ is incision rate, $g$ planetary gravity and $D_h$ hydraulic depth, equal to section area divided by top width. Calibrate exponents, coefficients and gravity consistently. Sample longitudinal drops over several distances, local curvature, roughness, discharge, velocity and receiving depth.

| Regime | Evidence to retain |
|---|---|
| Ordinary reach | Continuous wetted bed and moderate energy loss |
| Rapids | Rough steep reach with accelerated turbulent flow |
| Cascade | Repeated short drops, steps and intervening pools |
| Waterfall | Concentrated drop, credible lip, flow separation and landing zone |
| Plunge pool | Localized scour and a downstream recovery of bed elevation |
| Hydraulic jump | Supercritical approach and subcritical receiving conditions |

**Recommendation.** Protect surveyed breaks through fitting. Test for separation explicitly since a large Froude number alone cannot classify a waterfall. Use a parametric 3D patch for detached water, with trajectory, width and impact driven by the precomputed lip velocity, discharge, drop and gravity. A radial height field cannot describe a vertical sheet.

[Waterfall erosion research](https://agupubs.onlinelibrary.wiley.com/doi/10.1029/2024JF007792) supports multiple formation mechanisms. True caprock undercutting may eventually require vertical stratigraphy beyond the current surface sample.

## 15. Erosion, sediment and feedback

**Model.** Treat the terrain generator as a geological initial condition. Apply bounded hydrological adjustments with explicit accounting for transported material. For uplift $U$, erosion rate $E$, deposition rate $D$ and hillslope diffusivity $K_d$,

$$
\frac{\partial z}{\partial t}=U-E+D+\nabla\cdot(K_d\nabla z).
$$

For mobile sediment volume $V_s$ within a control region, use a second balance. Here $E_s$ and $D_s$ are volume rates of sediment entering transport by erosion and leaving it by deposition.

$$
\frac{\partial V_s}{\partial t}=Q_{s,\mathrm{in}}-Q_{s,\mathrm{out}}+E_s-D_s .
$$

Convert elevation change to volume with affected area and a consistent porosity convention. A reach carrying less than its transport capacity may entrain available material. Excess load deposits downstream. Account for sediment retained in lakes, exported to sea or stored on floodplains. Use the same transferred volume on both sides of each connection. [Stream-power modeling research](https://esurf.copernicus.org/articles/9/937/2021/) distinguishes detachment from transport limitations.

### Bounded preparation loop

1. Compute initial receivers, depressions, seasonal stages and formative discharge.
2. Survey the corridor, evaluate resistance, confinement and transport capacity, then propose cut and fill within geological bounds.
3. Apply changes to the bed and surrounding terrain. Preserve known lip and saddle controls unless the modeled erosion can move them.
4. Resurvey affected rims, divides and valley crossings. Recompute upstream catchment membership and downstream transfers where connectivity changed.
5. Check residuals and topology stability. Repeat within the budget, then perform a final hydraulic solve on the published bed.

| Scale | Responsible process |
|---|---|
| Continental | Primary rivers, anomalous depressions, major basin capture and regional uplift |
| Regional | Valley incision, reservoir outlets, sediment corridors and floodplains |
| Local | Banks, bars, bends, seepage faces, waterfalls and pools |

**Assumption.** The pilot’s [14 profile passes](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/evolution.rs#L347) are a useful engineering precedent. They do not establish geological elapsed time or convergence for coupled terrain evolution. Bound the changes per pass, monitor sediment residuals and record blocked or oscillating basins separately.

## 16. Inundation, seasonality and deltas

### Floodplain connectivity

**Model.** For a fixed reach or source region $C$, store the minimum stage required for water to reach a location over an available terrain path.

$$
H_{\mathrm{connect}}(x)=\min_{\pi:C\to x}\max_{y\in\pi}z(y).
$$

A low site behind a levee stays isolated until a path opens. For a sloping corridor use several reach controls or a stage offset relative to a longitudinal profile. Track which source reaches can inundate each region. During recession, water left behind a closed sill becomes local storage and then drains, infiltrates or evaporates.

### Precomputed seasonal solutions

**Recommendation.** Store monthly reach discharge and stage, reservoir storage and stage, active spillways, groundwater head, saturation, floodplain activation and inundation frequency. Close the annual storage cycle where a periodic equilibrium is intended. Report secular gains or losses separately. The current [station interpolation](../../vendor/igor-renderer/src/planet_generation/rivers/hydrology.rs#L282) provides a useful starting point, while [streamed water](../../crates/world-terrain/src/orbital_geography/water.rs#L1) uses reconciled levels and mean widths.

Interpolate smooth states within one connectivity regime. Add explicit event samples for drying, spilling, merging and separating. Use shared reservoir volume to recover one stage for every page. Monthly means alone cannot resolve flash floods. Prepare additional design-flow scenarios for extremes and keep their assumed frequencies explicit.

### Delta distributaries

At a split with no local loss or storage, approximate branch flows by

$$
Q_i=w_iQ_{\mathrm{in}},\qquad w_i\ge0,\qquad \sum_iw_i=1 .
$$

Estimate weights from channel conveyance, slope, downstream head and deposition. Account for sediment separately since its branch fractions can differ. Depositing material at a mouth can reduce capacity, build a bar and favor a second branch. A generalized graph permits both divergence and reconnection.

**Verified constraint.** [Terrain composition](../../vendor/igor-renderer/src/planet_generation.rs#L541) applies river deformation after coast formation, only on non-marine terrain. A delta advancing into shallow water therefore needs a shared land and bathymetry region. Recompute ocean connectivity, reconcile the coastline, and update marine receivers when deposition moves a boundary. Keep short-period ocean waves separate from the mean boundary used by drainage.

## 17. Immutable data and runtime queries

**Recommendation.** Publish five related layers. Keep the authoritative graph and seasonal states independent of camera level of detail. Spatial pages refer to shared objects by stable ID.

```text
PlanetHydrology
├─ Drainage topology   catchments • divides • depressions • sills
├─ Water network       sources • junctions • reaches • reservoirs
│                      groundwater exchange • marine outlets
├─ Hydraulic states    discharge • stage • storage • head • floods
├─ Surface geometry    bed changes • sections • footprints • drops
└─ Spatial index       planetary hierarchy • pages • LOD summaries
```

*Figure 7. Logical dataset. Local geometry can be regenerated without changing the identity of a water body.*

| Shared primitive | Uses |
|---|---|
| Point control | Source, confluence, spill sill, split or outlet |
| Curve with cross-sections | Gully, stream, river, distributary and asymmetric banks |
| Connected area with stage | Lake, pond, reservoir and retained floodwater |
| Scalar field patch | Saturation, groundwater head and reach-specific flood thresholds |
| Terrain displacement patch | Valley opening, bed incision, sediment fill and delta |
| Parametric 3D surface | Waterfall, steep cascade or another detached sheet |

### Consumer contract

A point query takes a planet-fixed direction, time or scenario, and evaluation footprint. Return ground elevation, water presence, stage, depth, velocity vector, discharge where defined, soil saturation, groundwater depth, flood frequency, water body ID, regime and permanence. Support a separate area query for streamed geometry and a 3D intersection query for detached surfaces. Distinguish unavailable data from physically dry ground.

Compute one final bed, resolve candidate surfaces by hydraulic membership and stage, then derive depth. At a junction or submerged channel, use shared controls to reconcile overlapping geometry. A wetland classification may coexist with a flowing surface. Preserve multiple environmental attributes rather than selecting a single exclusive water kind.

**Verified motivation.** [Lake tiles](../../crates/world-terrain/src/orbital_geography/water.rs#L274) choose the first lake-bearing corner and emit one stage over a quad. [Lake regions](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L1770) include adjacent cells. Nearby distinct lakes can therefore require finer clipping. Keep coarse visibility adjustments out of gameplay depth, and preserve native terrain exactly outside the support of deformation.

## 18. Planetary memory and spatial indexing

**Estimate.** For mean-sea-level radius $R=3{,}389{,}501.1$ m, surface area is $4\pi R^2\approx144.37$ million km². At nominal square spacing $d$, use $N\approx4\pi R^2/d^2$ and $32N$ bytes. The exact current cube count uses six faces. Figures assume full coverage and binary memory units.

| Nominal spacing or grid | Cells | At 32 bytes per cell |
|---|---:|---:|
| 10 km | 1.44 million | 44 MiB |
| 6 × 1,600 × 1,600 | 15.36 million | 469 MiB |
| 1 km | 144 million | 4.30 GiB |
| 210 m | 3.27 billion | 97.6 GiB |
| 100 m | 14.44 billion | 430 GiB |
| 30 m | 160 billion | 4.67 TiB |
| 10 m | 1.44 trillion | 42.0 TiB |
| 1 m | 144 trillion | 4.10 PiB |

This simple payload excludes temporary arrays, graph edges, additional seasonal fields and index duplication. Land-only storage reduces coverage. Even one 32-bit value for each of twelve months adds 48 bytes per cell. The 210 m regional pilot cannot be replicated uniformly within an ordinary client memory budget.

### Proposed sparse hierarchy

| Level | Initial spacing | Retained detail |
|---|---|---|
| Planetary | 2–5 km | Main drainage, forcing, major lakes and basin summaries |
| Regional | 100–500 m | Tributaries, secondary basins, wetland potential |
| Local | 10–50 m | Ponds, floodplains, valley floors and shorelines |
| Channel | 1–10 m selectively | Small streams, springs, banks and waterfalls |
| Rendering | Procedural | Fine appearance and animation |

Use the [terrain quadtree](../../crates/world-terrain/src/terrain_surface.rs#L80) for page addresses. Explicitly transform between the [equiangular drainage grid](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L178) and terrain tile coordinates. A shared face count does not guarantee identical parameterization.

Prioritize corridors, shores, saddles, fracture contacts, groundwater convergence, floodplains, coastal deposition and areas of coarse/fine disagreement. Also survey samples away from known water to estimate missed headwaters and isolated ponds. These spacings require calibration against error and storage budgets.

## 19. Indexing limits, page boundaries and caching

**Verified.** The [leveled terrain index](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L1616) bins influence capsules into several scales. Point queries inspect local candidates. Area queries have different costs. [Water reaches](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L1407) scan river caps and then vertices of candidate rivers. [Nearby lakes](../../vendor/igor-renderer/src/planet_generation/rivers.rs#L1043) scan the lake collection. The [pilot](../../vendor/igor-renderer/src/planet_generation/rivers/watershed.rs#L321) scans its reaches and clones matching complete ribbons.

The [packed index](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L1698) enforces `assert!(n < 1 << 24, "too many segments for the index");` for the indexed collection. Uniformly resampling the historical 809,000 km of valleys every 22 m would imply about 36.8 million stations, above the 16,777,216 exclusive bound. This projection illustrates the limit. No current overflow was measured.

### Boundary contract

**Recommendation.** Use stable global feature IDs and compact page-local indices. Store clipped segment ranges, adjacent tangent controls and conservative bounds for both wet and deformation extents. Clip references at seams without duplicating ownership or flow. Parent regions supply shared positions, stages, widths, incoming and outgoing water and sediment flux, spill levels and reservoir IDs. Child pages reconcile those transfers. Promote a newly discovered major outlet to the coarse graph before publishing.

| Cache tier | Contents |
|---|---|
| Always resident | World identity, coarse topology, major reservoir IDs, page directory and water coverage |
| Immutable streamed pages | Sections, spill controls, stage curves, groundwater, thresholds, displacement and local indices |
| Disposable geometry | Meshes, waterfall sheets, flow textures, foam, material wetness and camera-dependent detail |

```text
Seed and planet configuration → geology and terrain versions
                ↓
Climate and topology → balanced states and erosion revisions
                ↓
Regional geometry and page indices → presentation products
```

*Figure 8. Cache dependencies. Publish mutually consistent versions atomically.*

[Climate encoding](../../vendor/igor-renderer/src/planet_generation/climate.rs#L1067), [station snapshots](../../vendor/igor-renderer/src/planet_generation/rivers/hydrology.rs#L373) and [planet namespaces](../../vendor/igor-renderer/src/planet_generation.rs#L422) are precedents. A shader change invalidates presentation only. Evaporation changes may alter morphology. A ridge change can affect neighboring catchments and remote outlets. Prebuild or prefetch pages, use coherent parent data during misses and keep simulation out of frame-critical queries.

## 20. Pending terrain comparison against main

**Pending investigation.** No mathematical comparison of terrain generation against `main` was completed for this assessment. The source revisions in Section 1 define the reviewed experiment only. Neither historical routing column represents `main`. The earlier baked world and the watershed pilot also use different data and scales. There is no measured branch delta to report.

### Proposed comparison protocol

1. Record immutable client and renderer revisions for each baseline, including the actual submodule pointer for `main`. Identify differences in coordinate conventions, sea-level datum, terrain inputs and available generation modes before choosing comparable configurations.
2. Hold seeds, planetary radius, depth, sampled directions, terrain footprints, precision and weighting fixed. Compare native terrain with hydrology disabled first. Compare matched enabled modes separately, only where equivalent controls exist.
3. Sample by equal surface area and stratify coastline, continental interior, mountain ranges, lowlands, basin rims and tile seams. Retain all strata even when a location switches land or marine class. Report unmatched coverage explicitly.
4. Distinguish changes in native relief from the deformation added by hydrology. Compare distributions of elevation, slope, curvature, hypsometry, depression area and capacity, spill height, outlet assignment and divide displacement at multiple resolutions.
5. For comparable wet runs, also measure cut and fill volumes, profile residuals, catchment reassignment, wet footprint and water-budget closure. Retain per-seed results, quantify uncertainty and report outliers.

### Proposed statistics

Let $\delta_i=z_{\mathrm{experiment},i}-z_{\mathrm{main},i}$ and $a_i$ be the surface-area weight at matched point $i$. Use signed bias, root-mean-square difference and positive fill and cut volumes.

$$
\bar{\delta}=\frac{\sum_i a_i\delta_i}{\sum_i a_i},
\qquad \mathrm{RMS}=\sqrt{\frac{\sum_i a_i\delta_i^2}{\sum_i a_i}} .
$$

$$
V_{\mathrm{fill}}=\sum_i a_i[\delta_i]_+,\qquad
V_{\mathrm{cut}}=\sum_i a_i[-\delta_i]_+ .
$$

These volumes approximate differences between sampled surfaces. Apply the same statistics to each branch’s enabled-minus-native deformation to isolate the hydrological contribution. Signed means can conceal compensating excavation and fill. Report weighted quantiles and exceedance areas alongside them.

## 21. Computational complexity

**Estimates.** Let $N$ count global cells, $F$ additional refined cells, $V,E$ graph vertices and edges, $B$ reservoir controls, $S$ channel stations, $M$ seasonal states, $I$ terrain iterations and $P$ index entries. Symbols in this section denote counts. Assume bounded terrain degree and bounded cost per terrain sample.

| Offline operation | Cost under stated assumptions |
|---|---|
| Terrain sampling and gradients | $O(N+F)$ |
| Global binary-heap priority flood | $O(N\log N)$ |
| Sorted global depression hierarchy | $O(N\log N)$ |
| One acyclic accumulation | $O(V+E)$ |
| Reservoir curve preparation | $O(N\log N)$ for disjoint cell sets with shared child summaries |
| Seasonal routing | $O(M(V+E))$ on an acyclic network |
| Reservoir balance | $O(MBk)$ for $k$ iterations with bounded curve lookup |
| Regional groundwater | $O(k_gF)$ per state for $k_g$ sparse iterations |
| Local erosion with fixed topology | $O(I(S+F))$ with bounded neighborhoods |
| Sorting spatial references | $O(P\log P)$ including duplicated references |

Repeated global rerouting can add $O(IN\log N)$. Add local sorting or flooding for each refined region, and multiply by seasonal spin-up cycles where needed. Binary search on a curve with $b$ breakpoints adds a $\log b$ factor per lookup. Coupled backwater components and full climate preparation require separate solver budgets. Materializing every ancestor’s cell list can defeat the disjoint-set estimate.

The current [weighted isotonic fit](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L407) merges sorted vectors and recomputes quantiles. Repeatedly absorbing singletons into a growing block can take $O(s^2)$ work on a reach of $s$ stations. Profile before globally increasing station density. Consider hierarchical fitting or a weighted order-statistics structure.

| Runtime target | Expected resident-data work |
|---|---|
| Point sample, depth, velocity or deformation | $O(L+c)$ for hierarchy depth $L$ and local candidates $c$ |
| Seasonal interpolation or stage by dense local ID | $O(1)$ per control with direct access |
| Tile-aligned water enumeration | $O(L+c)$ with cached page references |
| Geometry publication | Lookup plus $O(G)$ for $G$ emitted elements |

These are design targets. General region queries also pay for every visited page. Disk I/O, binary searches, overlapped bounds and dense deltas can dominate. Measure cold and warm cases separately.

## 22. Migration and development phases

**Recommendation.** Establish stable identity, ownership, spatial pages and versioned cache dependencies from the first phase. Maintain existing river consumers through derived views while introducing a common point and area query. Each phase should leave a testable dataset.

### Phase 1 — Common topology and contracts

Move the logical ownership of drainage upstream of named rivers. Retain terrain-driven receivers, catchments, divides, nested storage, spill edges and multiple outgoing connections. Define elevation datum, units, page addressing, precision and ownership. Produce deterministic IDs and separate potential from active flow. Preserve the existing skeleton as an optional corridor proposal and regression reference.

**Exit criterion.** A synthetic split and rejoin, two adjacent reservoirs and a cube seam can be represented and queried without losing identity.

### Phase 2 — Water accounting

Integrate monthly climate components and reservoir curves. Solve linked lakes, terminal basins and seasonal outlets. Account for flooded land replacement, channel losses, groundwater transfers and ice. Store all sinks and unresolved residuals explicitly.

**Exit criterion.** Cell, reach, reservoir and planetary budgets close within declared numerical tolerances over the same interval.

### Phase 3 — Regional watershed refinement

Automate regional selection, apply shared boundary conditions, re-evaluate saddles and support sub-grid tributaries. Retain the pilot’s bank surveys, bend synthesis, geological bounds and longitudinal controls. Add sediment accounting and rerouting after significant deformation.

**Exit criterion.** Refinement preserves parent fluxes or propagates a documented topology correction. Neighboring pages agree independently of build order.

### Phase 4 — Hydrological environments

Generate groundwater emergence, wet soils, seasonal ponds, wetland conditions, connected floodplains, rapids, waterfalls and cascades. Replace independently synthesized marsh pools progressively with budgeted local storage. Expose ecology inputs independently of rendered water.

**Exit criterion.** The same bed and hydraulic state support collision, terrain materials, vegetation and water geometry at shared controls.

### Phase 5 — Coastal and seasonal completion

Add sedimentary deltas, distributaries, marine bathymetry reconciliation, reservoir merging and separation, event thresholds and optional extreme-flow snapshots. Publish the completed dataset for streamed gameplay.

**Exit criterion.** Coastal splits conserve water and sediment. Seasonal changes require only lookup, interpolation and local geometry updates at runtime.

## 23. Verification and open assumptions

**Proposed validation.** Begin with analytic synthetic fixtures, then evaluate multiple planetary seeds and scales. Record solver tolerances, hardware, cache state, sampling weights and elapsed preparation separately. No pass result is claimed here.

| Fixture or measurement | Required invariant |
|---|---|
| Closed pan and two connected lakes | No export below an active sill. Inflow, evaporation, seepage, outflow and storage change reconcile. |
| Nested lake filling and drawdown | Connected water shares stage. Merging and separation preserve volume without double counting. |
| Y junction and delta with rejoining arms | Water and sediment partition correctly. No unexplained source, sink or cycle. |
| Spring above a losing reach | Groundwater emergence debits storage. Infiltration appears once as recharge or explicit export. |
| Plane, gorge, lip and plunge pool | Feasible downstream energy, consistent bed and depth, protected drops and physically possible pool recovery. |
| Levee and adjacent low hollow | No inundation before a connected path opens. Trapped water drains or remains in storage. |
| Cube seam and mixed resolutions | Shared geometry, widths, levels, IDs and fluxes agree. Unaffected native terrain is preserved. |
| Different scheduling and camera paths | Equivalent prepared data and deterministic ownership independent of build order and viewpoint. |
| Remote feature growth and dense local pages | Local lookup cost tracks local candidates. Report memory, tail latency, I/O and index fan-out. |
| Cache dependency changes | Relevant inputs invalidate dependent states. Presentation changes reuse valid hydrology. |

### Assumptions requiring future validation

Calibrate geological conductivity, groundwater storage, channel initiation, roughness, erosion laws and sediment capacity. Determine whether the reduced aquifer model supports the desired springs and whether the monthly cycle needs additional transition states. Test coarse routing sensitivity and the rate of missed isolated water bodies. Measure refinement coverage, page payloads, solver convergence, memory peaks and streaming latency before committing to global density.

**Decision for review.** Preserve drainage potential and solve storage and transport before producing feature geometry. This lets a reach dry, a spillway activate, or a lake become a wetland without changing the underlying representation. Future detailed aquifers, vertical stratigraphy and transient floods may need specialized solvers. Explicit exchange budgets and shared spatial controls give those extensions a defined integration point.

## 24. Source guide and publication notes

**Verified source map.** Markdown links use repository-relative paths at the Section 1 baseline. PDF links pin the corresponding commits. In the renderer, generation modules reside under `src/planet_generation/`. The client owns composition and the streamed consumer. The renderer owns the surveyed planet, climate and current river generators.

| Concern | Primary reading |
|---|---|
| Launch and composition | [Hydrology switches](../../apps/world-client/src/ocean_planet.rs#L185), [build sequence](../../apps/world-client/src/ocean_planet.rs#L341), [planet sample](../../vendor/igor-renderer/src/planet_generation.rs#L541) |
| Geography and forcing | [Rock materials](../../vendor/igor-renderer/src/planet_generation/geology/rock.rs#L36), [structures](../../vendor/igor-renderer/src/planet_generation/geology.rs#L150), [permeability](../../vendor/igor-renderer/src/planet_generation/climate/surface.rs#L93), [monthly partition](../../vendor/igor-renderer/src/planet_generation/climate.rs#L998) |
| Older drainage foundation | [Routing loop](../../vendor/igor-renderer/src/planet_generation/hydrology.rs#L383), [join tree](../../vendor/igor-renderer/src/planet_generation/hydrology/depressions.rs#L7), [reservoir stages](../../vendor/igor-renderer/src/planet_generation/hydrology/lakes.rs#L528), [transfer solve](../../vendor/igor-renderer/src/planet_generation/hydrology/lakes.rs#L684) |
| Current network | [Routing choice](../../vendor/igor-renderer/src/planet_generation/rivers.rs#L513), [terrain accumulation](../../vendor/igor-renderer/src/planet_generation/rivers/drainage.rs#L704), [channel losses](../../vendor/igor-renderer/src/planet_generation/rivers/hydrology.rs#L858), [profiles](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L843) |
| Watershed pilot | [Survey and saddles](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/survey.rs#L195), [evolution](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/evolution.rs#L284), [source fitting](../../vendor/igor-renderer/src/planet_generation/rivers/watershed/source.rs#L29), [water sampling](../../vendor/igor-renderer/src/planet_generation/rivers/watershed.rs#L227) |
| Queries and rendering | [Terrain bins](../../vendor/igor-renderer/src/planet_generation/rivers/terrain.rs#L1616), [tile hierarchy](../../crates/world-terrain/src/terrain_surface.rs#L80), [water construction](../../crates/world-terrain/src/orbital_geography/water.rs#L96) |
| Legacy reference | [Offline routing](../../crates/world-generation/src/hydrology.rs#L1), [surface queries](../../crates/world-core/src/heights.rs#L214), [bake description](../HYDROLOGY.md) |
| Historical evidence | [Planetary comparison](../../vendor/igor-renderer/docs/river-routing-terrain.md#L111), [pilot record](../watershed-pilot.md) |

### Technical literature

- [Fill–Spill–Merge](https://esurf.copernicus.org/articles/9/105/2021/index.html) describes redistribution through depression hierarchies. [USGS groundwater and surface water](https://pubs.usgs.gov/circ/circ1186/html/gw_effect.html) covers spring and wetland exchange.
- [EPA wetland classification](https://www.epa.gov/wetlands/classification-and-types-wetlands) provides ecological context. [HEC-RAS hydraulic reference](https://www.hec.usace.army.mil/software/hec-ras/documentation/HEC-RAS%20Hydraulic%20Reference%20Manual-v6.4.1.pdf) covers energy losses and channel conveyance.
- [Large-scale stream-power modeling](https://esurf.copernicus.org/articles/9/937/2021/) discusses sediment transport limitations. [Waterfall erosion and process modeling](https://agupubs.onlinelibrary.wiley.com/doi/10.1029/2024JF007792) discusses lithologic controls and self-formed waterfalls.

### Maintaining the report

Edit `docs/research/planetary-hydrology-architecture.md` first. It contains the section numbers, equations, tables, diagrams and relative source links. Keep the assessment baseline fixed unless repeating the review. Publish the PDF from that source with a generated contents page. For a portable edition, use a Markdown processor with pipe tables, TeX math and fenced text, a Unicode monospaced diagram font and a Unicode TeX engine. Check equations, diagram alignment, links and page boundaries before committing both files.
