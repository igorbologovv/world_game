import os
import numpy as np
P = os.environ.get("AUDIT_PROBE", "probe") + "/rivers.csv"
rows = [l.strip().split(",") for l in open(P) if not l.startswith("#")]
a = np.array([[float(x) if x not in ("NaN", "nan") else np.nan for x in r] for r in rows])
reach, k, dist, q, water, half, bed, cell, lake, dry0, dryw, drymw = [a[:, i] for i in range(12)]
fps = [0.65, 5.2, 20.7, 82.7, 331.0]
off_names = ["0.5w", "w", "2w", "100m", "300m"]
col = 12
G = {}
for fp in fps:
    g0 = a[:, col]; rd = a[:, col + 1]; col += 2
    lat = {}
    for o in off_names:
        lat[o] = (a[:, col], a[:, col + 1]); col += 2
    G[fp] = (g0, rd, lat)
extp, extm = a[:, col], a[:, col + 1]
w = 2 * half
in_lake = lake >= 0
land = ~np.isnan(G[0.65][0])
riv = land & ~in_lake
print("vertices", len(a), " on land not in lake cell", riv.sum(), " in lake cells", (in_lake & land).sum())
print("Q p50/p90/max", np.nanpercentile(q[riv], [50, 90, 100]))
print("bed below dry ground at centre (cut), fine LOD: p50/p90/p99/max", np.round(np.nanpercentile((dry0 - bed)[riv], [50, 90, 99, 100]), 2), " bed above dry ground (fill) share", np.mean((bed - dry0)[riv] > 0.5).round(3), " p99 fill", np.round(np.nanpercentile((bed - dry0)[riv], 99), 2))
print("water minus dry (uncarved) ground at centre: p10/p50/p90/p99", np.round(np.nanpercentile((water - dry0)[riv], [10, 50, 90, 99]), 2), " share water above uncarved ground", np.mean((water - dry0)[riv] > 0).round(3))
print("water minus dry ground at +-w (floodplain beside channel): p50/p90/p99", np.round(np.nanpercentile((water - np.fmin(dryw, drymw))[riv], [50, 90, 99]), 2),
      " share water > lower bank ground +-w by >0.5 m", np.mean((water - np.fmin(dryw, drymw))[riv] > 0.5).round(3))
for fp in fps:
    g0, rd, lat = G[fp]
    depth = water - g0
    has = rd >= 0
    s = f"fp {fp:6.2f}: centre depth p10/p50/p90 {np.round(np.nanpercentile(depth[riv], [10, 50, 90]), 2)}  dry-centre(<-0.25) {np.mean(depth[riv] < -0.25):.3f}  river_water flag {np.mean(has[riv]):.3f}"
    for o in ["w", "2w", "100m"]:
        gl = np.fmin(*lat[o])
        s += f" | water-ground@{o} p50 {np.nanpercentile((water - gl)[riv], 50):6.2f} >0.5m {np.mean((water - gl)[riv] > 0.5):.2f}"
    print(s)
ext = extp + extm
print("\nfine-LOD lateral extent of terrain below water surface (both sides) vs channel width w:")
ratio = ext / w
print("  extent/w p10/p50/p90/p99", np.round(np.nanpercentile(ratio[riv], [10, 50, 90, 99]), 2), " extent m p50/p90", np.round(np.nanpercentile(ext[riv], [50, 90]), 1),
      " share extent > 2w:", np.mean(ratio[riv] > 2).round(3), " >= 1500m cap (one side):", np.mean((np.fmax(extp, extm) >= 1499)[riv]).round(3))
# Drawn ribbon levels at coarse LOD: unresolved => max(water, terrain + lift)
for fp in [20.7, 82.7, 331.0]:
    g0 = G[fp][0]
    lift = 0.3 + 0.03 * fp
    drawn = np.fmax(water, g0 + lift)
    resolved = (0.65 * w) >= fp
    print(f"fp {fp}: resolved {np.mean(resolved[riv]):.2f}; drawn-ribbon elevation above simulated water p50/p90/max {np.round(np.nanpercentile((drawn - water)[riv & ~resolved], [50, 90, 100]), 2)}; drawn half-width/true half-width p50 {np.nanmedian((np.fmax(0.5*(half+0.65*w), 0.2*fp)/half)[riv & ~resolved]):.2f}")
# Rendered water vs normal depth: water - bed
print("\nwater - bed (profile) p10/p50/p90/max", np.round(np.nanpercentile((water - bed)[riv], [10, 50, 90, 100]), 2))
