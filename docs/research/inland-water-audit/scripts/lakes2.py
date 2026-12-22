import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *

h = read_snapshot()
L = h["lakes"]
mean = f32("final.f32").astype(np.float64)
initial = f32("initial.f32").astype(np.float64)
alluv = f32("alluvium.f32").astype(np.float64)
cover = f32("cover.f32").astype(np.float64)
emerged = u8("emerged.u8")
imar = u8("initial_marine.u8")
lakemask = u8("lake.u8")
H = h["height"].astype(np.float64)
A = AREA
land = ~h["marine"]
delta = mean - initial


def weir_head(q):
    w = 4.8 * np.sqrt(q)
    return (q / (1.7 * w)) ** (2 / 3)


def manning_depth(q, s):
    s = max(s, 1e-6)
    n = min(0.03 + 0.35 * np.sqrt(max(s - 1e-3, 0)), 0.07)
    w = 4.8 * np.sqrt(q)
    return (q * n / (w * np.sqrt(s))) ** 0.6


print("raw lake.u8 values:", np.unique(lakemask, return_counts=True))
inund = np.zeros((ROWS, COLS), bool)
stage_map = np.full((ROWS, COLS), np.nan)
lake_id = np.full((ROWS, COLS), -1)
for i, l in enumerate(L):
    a, b = h["loff"][i], h["loff"][i + 1]
    c = h["lcel"][a:b].astype(np.int64); w = h["lwet"][a:b]
    y, x = np.divmod(c, COLS)
    wet = w > 0
    inund[y[wet], x[wet]] = True
    stage_map[y, x] = l["stage"]
    lake_id[y, x] = i
print("saved lake.u8 (final evolution step) cells", (lakemask > 0).sum(), " recovered inundated cells", inund.sum(), " agree", ((lakemask > 0) == inund)[land].mean())

print("\nSediment change in inundated cells: delta p10/p50/p90", np.percentile(delta[inund], [10, 50, 90]), "  cover p50/p90", np.percentile(cover[inund], [50, 90]))
print("on all land: delta p10/p50/p90", np.percentile(delta[land], [10, 50, 90]))
print("inundated cells on emerged (new) land:", (inund & (emerged > 0)).sum(), " on initially marine:", (inund & (imar > 0)).sum())

print("\nShallow-lake mechanics for the 40 largest lakes")
wetL = [i for i in range(len(L)) if L[i]["area"] > 0]
wetL.sort(key=lambda i: -L[i]["area"])
print(" id  st area   meanD  weirH  QoutOrIn  dH(floor->spill) delta_med  delta_max cover_med emerged% initLake% relief_std floor_std")
rows = []
for i in wetL[:40]:
    l = L[i]
    a, b = h["loff"][i], h["loff"][i + 1]
    c = h["lcel"][a:b].astype(np.int64); w = h["lwet"][a:b]
    y, x = np.divmod(c[w > 0], COLS)
    q = l["outflow"] if l["state"] == 2 else l["inflow"]
    md = l["volume"] / l["area"]
    wh = weir_head(q) if q > 0 else 0
    ini_lake = (initial[y, x] < l["stage"]).mean()
    rows.append((i, md, wh))
    print(f"{i:5d} {l['state']} {l['area']/1e6:6.1f} {md:6.1f} {wh:5.2f} {q:8.2f} {l['spill_m']-l['floor_m']:7.1f} {np.median(delta[y,x]):8.1f} {delta[y,x].max():8.1f} {np.median(cover[y,x]):7.1f} {100*(emerged[y,x]>0).mean():5.0f} {100*ini_lake:5.0f} {np.std(initial[y,x]):7.1f} {np.std(H[y,x]):7.1f}")

# All overflowing wet lakes: compare mean depth against the outlet weir head
md = []; wh = []; ar = []
for i in wetL:
    l = L[i]
    if l["state"] != 2: continue
    md.append(l["volume"] / l["area"]); wh.append(weir_head(l["outflow"]) if l["outflow"] > 0 else 0); ar.append(l["area"])
md = np.array(md); wh = np.array(wh); ar = np.array(ar)
print("\noverflowing wet lakes", len(md), " mean depth < weir head:", (md < wh).sum(), f"area {ar[md < wh].sum()/1e6:.1f} km2 of {ar.sum()/1e6:.1f}")
print(" mean depth < 2 m:", (md < 2).sum(), f"area {ar[md < 2].sum()/1e6:.1f} km2;  < 1 m: {(md<1).sum()} area {ar[md<1].sum()/1e6:.1f} km2")
allA = np.array([L[i]["area"] for i in wetL]); allMD = np.array([L[i]["volume"] / L[i]["area"] for i in wetL])
for t in [1, 2, 5, 10, 50]:
    print(f" all wet lakes with mean depth < {t} m: {(allMD < t).sum()} lakes, {allA[allMD < t].sum()/1e6:.1f} km2 ({allA[allMD < t].sum()/allA.sum():.2%} of lake area)")
# Area-weighted depth distribution of all inundated cells
d = (stage_map - H)[inund]
aw = A[inund]
o = np.argsort(d); cw = np.cumsum(aw[o]) / aw.sum()
print("\ninundated-cell depth (stage - drainage floor), area-weighted percentiles 10/25/50/75/90/99:", [round(float(d[o][np.searchsorted(cw, q)]), 2) for q in [0.1, 0.25, 0.5, 0.75, 0.9, 0.99]])
for t in [0.5, 1, 2, 5]:
    print(f"  share of inundated area shallower than {t} m: {aw[d < t].sum()/aw.sum():.3f}")
