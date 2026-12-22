import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *
PD = os.environ.get("AUDIT_PROBE", "probe") + "/"
h = read_snapshot(); L = h["lakes"]
mean = f32("final.f32").astype(np.float64); initial = f32("initial.f32").astype(np.float64)
H = h["height"].astype(np.float64); land = ~h["marine"]; A = AREA
delta = mean - initial
rd = lambda name: np.fromfile(PD + name, "<f4").reshape(ROWS, COLS).astype(np.float64)
fps = [0.65, 20.7, 82.7, 331, 1324]
inund = np.zeros((ROWS, COLS), bool); stage = np.full((ROWS, COLS), np.nan); lid = np.full((ROWS, COLS), -1)
wetfrac = np.zeros((ROWS, COLS))
for i, l in enumerate(L):
    a, b = h["loff"][i], h["loff"][i + 1]
    c = h["lcel"][a:b].astype(np.int64); w = h["lwet"][a:b]
    y, x = np.divmod(c, COLS); stage[y, x] = l["stage"]; lid[y, x] = i; wetfrac[y, x] = w
    inund[y[w > 0], x[w > 0]] = True
q = h["discharge"]
print("== Cell-centre rendered terrain vs evolution cell mean (dry = window terrain, no hydrology)")
for i, fp in enumerate(fps):
    d = rd(f"dry_fp{i}.f32"); f = rd(f"full_fp{i}.f32")
    m = land & np.isfinite(d)
    r = (d - mean)[m]
    print(f" fp {fp:7.2f}: dry-mean p1/p10/p50/p90/p99 {np.round(np.percentile(r,[1,10,50,90,99]),1)}  |dry-mean|>10 m share {np.mean(np.abs(r)>10):.3f}")
    li = m & inund
    print(f"      lake cells: full-dry p1/p50/p99 {np.round(np.percentile((f-d)[li],[1,50,99]),2)}; full - drainage floor p1/p50/p99 {np.round(np.percentile((f-H)[li],[1,50,99]),2)}; depth(stage-full) p50 {np.median((stage-f)[li]):.2f}, dry centres (full>=stage) {np.mean(f[li]>=stage[li]):.3f}")
    ri = m & ~inund & (q >= 10)
    print(f"      river cells Q>=10: full-dry p1/p50/p99 {np.round(np.percentile((f-d)[ri],[1,50,99]),2)}")
    oth = m & ~inund & (q < 10)
    print(f"      other land: full-dry nonzero share {np.mean(np.abs((f-d)[oth])>0.01):.4f}")

print("\n== Sub-cell (4x4) sampling")
names = ["dry_mean", "dry_std", "dry_min", "full_mean", "support", "wet", "wet_depth", "count"]
for i, fp in enumerate([0.65, 82.7, 331]):
    s = np.fromfile(PD + f"sub_fp{i}.f32", "<f4").reshape(ROWS, COLS, 8).astype(np.float64)
    S = {n: s[:, :, k] for k, n in enumerate(names)}
    m = land & np.isfinite(S["dry_mean"])
    if i == 0:
        r = (S["dry_mean"] - mean)[m]
        print(f" fp {fp}: 4x4 sub-cell mean of window terrain minus evolution cell mean: p1/p10/p50/p90/p99 {np.round(np.percentile(r,[1,10,50,90,99]),2)}, area-weighted mean {np.average(r, weights=A[m]):.3f} m")
        for lab, sel in [("infilled delta>50m", m & (delta > 50)), ("eroded delta<-50m", m & (delta < -50)), ("unchanged |delta|<2", m & (np.abs(delta) < 2))]:
            print(f"   sub-cell relief std {lab:22s}: p50 {np.median(S['dry_std'][sel]):6.2f} p90 {np.percentile(S['dry_std'][sel],90):6.2f}   (n={sel.sum()})")
        print(f"   inundated cells: sub-cell relief std of window terrain p50 {np.median(S['dry_std'][m&inund]):.2f} p90 {np.percentile(S['dry_std'][m&inund],90):.2f}; full (with lake floor) mean - drainage floor p50 {np.median((S['full_mean']-H)[m&inund]):.2f}")
    wet = S["wet"]; sup = S["support"]
    rendered_area = (wet * A)[m].sum()
    inside = (wet * A)[m & inund].sum(); outside = (wet * A)[m & ~inund].sum()
    print(f" fp {fp}: rendered lake area (support & terrain<stage) {rendered_area/1e6:.1f} km2 [in solver-wet cells {inside/1e6:.1f}, outside {outside/1e6:.1f}]  vs solver {sum(L['area'])/1e6:.1f} km2;"
          f" solver-wet cells rendered dry share {np.average(1-wet[m&inund], weights=A[m&inund]):.3f}; mean rendered depth (wet pts) {np.average(S['wet_depth'][m&(wet>0)], weights=(wet*A)[m&(wet>0)]):.2f} m")
    # per-lake rendered area for the top lakes
    if i in (0, 2):
        top = np.argsort(-L["area"])[:12]
        out = []
        for k in top:
            sel = m & (lid == k)
            ring = m & (lid != k)
            out.append(f"{k}:{L[k]['area']/1e6:.1f}->{(wet*A)[sel].sum()/1e6:.1f}")
        print("   top lakes solver->rendered km2:", ", ".join(out))
