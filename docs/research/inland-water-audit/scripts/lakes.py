import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *

h = read_snapshot()
L = h["lakes"]
mean = f32("final.f32").astype(np.float64)
trough = f32("trough.f32").astype(np.float64)
frac = f32("channel_fraction.f32").astype(np.float64)
initial = f32("initial.f32").astype(np.float64)
floor_saved = mean + frac * trough - np.where(frac > 0, trough, 0)
interfluve = mean + frac * trough
H = h["height"].astype(np.float64)
A = AREA
land = ~h["marine"]
print("recovered floor vs reconstructed formula: max |diff|", np.abs(H - floor_saved)[land].max())
print("cells with channel floor (f>0):", (frac[land] > 0).mean(), " f==1:", (frac[land] >= 1).mean())
print("trough depth on f>0 land: p50/p90/p99/max", np.percentile(trough[land & (frac > 0)], [50, 90, 99, 100]))
print("mean - floor on land: p50/p90/p99/max", np.percentile((mean - H)[land], [50, 90, 99, 100]))

rows = []
wet_solver = np.zeros((ROWS, COLS))
for i, l in enumerate(L):
    a, b = h["loff"][i], h["loff"][i + 1]
    cells = h["lcel"][a:b]; w = h["lwet"][a:b]
    y, x = np.divmod(cells.astype(np.int64), COLS)
    st = l["stage"]
    fl = H[y, x]; mn = mean[y, x]; tf = interfluve[y, x]; ff = frac[y, x]; ar = A[y, x]
    wet_solver[y, x] = w
    below = fl < st
    # depth to drainage floor (solver), and to cell mean (evolved terrain)
    d_floor = np.clip(st - fl, 0, None)
    d_mean = np.clip(st - mn, 0, None)
    # two-level subgrid inundation: floor strip (f) and interfluve (1-f)
    fshare = np.where(ff > 0, ff, 1.0)
    sub_area = np.where(fl < st, fshare * ar, 0) + np.where((ff > 0) & (ff < 1) & (tf < st), (1 - ff) * ar, 0)
    sub_vol = np.where(fl < st, fshare * ar * (st - fl), 0) + np.where((ff > 0) & (ff < 1) & (tf < st), (1 - ff) * ar * (st - tf), 0)
    rows.append(dict(id=i, state=int(l["state"]), cells=int((w > 0).sum()), area=l["area"], vol=l["volume"],
                     stage=st, floor=l["floor_m"], spill=l["spill_m"], inflow=l["inflow"], outflow=l["outflow"], evap=l["evap"], precip=l["precip"],
                     catch=l["catch_area"], maxd_floor=d_floor.max() if len(d_floor) else 0,
                     area_mean=(ar * (mn < st)).sum(), vol_mean=(ar * d_mean).sum(), sub_area=sub_area.sum(), sub_vol=sub_vol.sum(),
                     wet_area_mean_below=(ar * w * (mn < st)).sum(),
                     d_floor=d_floor[w > 0], ar=ar[w > 0], cells_xy=(y[w > 0], x[w > 0]), dmean=d_mean[w > 0]))
import pickle
pickle.dump(dict(rows=[{k: v for k, v in r.items() if k not in ("cells_xy",)} for r in rows]), open("lakes.pkl", "wb"))

wet = [r for r in rows if r["area"] > 0]
print("lakes", len(L), "wet", len(wet), "states(dry,term,over)", np.bincount(L["state"]))
areas = np.array([r["area"] for r in wet])
print("total solver area km2", areas.sum() / 1e6, "volume km3", sum(r["vol"] for r in wet) / 1e9)
print("total area where cell MEAN < stage km2", sum(r["area_mean"] for r in wet) / 1e6, "vol over mean km3", sum(r["vol_mean"] for r in wet) / 1e9)
print("total two-level subgrid area km2", sum(r["sub_area"] for r in wet) / 1e6, "vol km3", sum(r["sub_vol"] for r in wet) / 1e9)
cells = np.array([r["cells"] for r in wet])
print("cells per wet lake: p50/p90/p99/max", np.percentile(cells, [50, 90, 99, 100]), " single-cell lakes", (cells == 1).sum(), "<=4", (cells <= 4).sum())
for thr in [0.1, 1, 5, 10, 50]:
    sel = areas >= thr * 1e6
    print(f"lakes >= {thr} km2: {sel.sum()}  area share {areas[sel].sum() / areas.sum():.3f}")
order = np.argsort(-areas)
print()
print("id state cells area_km2 vol_km3 mean_d max_d stage spill floor  meanArea_km2 subArea_km2 subVol_km3  d_p10 d_p50 d_p90 frac<2m frac<5m  inflow outflow evap catch_km2")
for k in order[:25]:
    r = wet[k]
    d = r["d_floor"]; ar = r["ar"]
    wsum = ar.sum()
    def wp(q):
        o = np.argsort(d); c = np.cumsum(ar[o]) / wsum
        return d[o][np.searchsorted(c, q)]
    print(f"{r['id']:5d} {r['state']} {r['cells']:5d} {r['area']/1e6:8.2f} {r['vol']/1e9:7.3f} {r['vol']/r['area']:6.1f} {r['maxd_floor']:6.1f} {r['stage']:7.1f} {r['spill']:7.1f} {r['floor']:7.1f}"
          f" {r['area_mean']/1e6:8.2f} {r['sub_area']/1e6:8.2f} {r['sub_vol']/1e9:7.3f}  {wp(0.1):5.1f} {wp(0.5):5.1f} {wp(0.9):5.1f} {(ar*(d<2)).sum()/wsum:.2f} {(ar*(d<5)).sum()/wsum:.2f}"
          f" {r['inflow']:8.2f} {r['outflow']:8.2f} {r['evap']:6.2f} {r['catch']/1e6:8.1f}")
