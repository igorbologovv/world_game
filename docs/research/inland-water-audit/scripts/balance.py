import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *
h = read_snapshot(); L = h["lakes"]; D = h["depr"]
land = ~h["marine"]; A = AREA
R = h["runoff"].astype(np.float64); P = h["precip"].astype(np.float64); E = h["lake_evap"].astype(np.float64)
Y = 365.25 * 86400 if False else 12 * (365.2425 * 86400 / 12)
print("land mean P, R, lake E (mm/yr):", np.average(P[land], weights=A[land]).round(1), np.average(R[land], weights=A[land]).round(1), np.average(E[land], weights=A[land]).round(1))
print("cells with runoff==0 on land:", (R[land] <= 0).sum(), " lake_evap < P - R (violations):", ((E < P - R - 1e-3) & land).sum())
st = L["state"]
res_over = L["outflow"] - (L["inflow"] + L["precip"] - L["evap"])
res_term = L["inflow"] + L["precip"] - L["evap"]
print("overflowing |outflow-(in+P-E)| max", np.abs(res_over[st == 2]).max(), "  terminal |in+P-E| max", np.abs(res_term[st == 1]).max())
# dry sinks
dry = np.flatnonzero(st == 0)
print("dry sinks", len(dry), " area>0:", (L['area'][dry] > 0).sum(), " inflow p50/max", np.percentile(L["inflow"][dry], [50, 100]),
      " depth spill-floor p50/p90", np.percentile((L["spill_m"] - L["floor_m"])[dry], [50, 90]))
fl = L["floor"][dry].astype(np.int64); fy, fx = np.divmod(fl, COLS)
print("  dry sink floor runoff mm/yr p50", np.median(R[fy, fx]), " floor P", np.median(P[fy, fx]), " floors on marine-adjacent?", None)
# Are dry sinks just routing-through cells? catchment of dry
print("  dry sink catchment area km2 p50/p90/max", np.percentile(L["catch_area"][dry] / 1e6, [50, 90, 100]))
# terminal lakes
t = np.flatnonzero(st == 1)
ratio = L["catch_area"][t] / np.maximum(L["area"][t], 1)
print("terminal lakes", len(t), " area km2 total", L["area"][t].sum() / 1e6, " freeboard (spill-stage) m p10/p50/p90", np.percentile((L["spill_m"] - L["stage"])[t], [10, 50, 90]).round(2))
print("  catchment/lake area p10/p50/p90", np.percentile(ratio, [10, 50, 90]).round(1), " E/P on lake p50", np.median(L["evap"][t] / np.maximum(L["precip"][t], 1e-12)).round(2))
big_t = t[np.argsort(-L["area"][t])[:8]]
for k in big_t:
    l = L[k]
    print(f"  terminal {k}: area {l['area']/1e6:.2f} km2, depth max {l['stage']-l['floor_m']:.1f} m, freeboard {l['spill_m']-l['stage']:.1f} m, inflow {l['inflow']:.3f}, P {l['precip']:.3f}, E {l['evap']:.3f} m3/s, catch {l['catch_area']/1e6:.1f} km2")
# Overflowing lakes: outflow vs evaporation
o = np.flatnonzero((st == 2) & (L["area"] > 0))
eratio = L["evap"][o] / np.maximum(L["inflow"][o] + L["precip"][o], 1e-12)
print("overflowing wet lakes", len(o), " E/(inflow+P) p50/p90/max", np.percentile(eratio, [50, 90, 100]).round(3))
# seasonal stage range of overflowing lakes from the outlet regime (weir), and terminal-lake storage swing
reg = h["regime"].astype(np.float64); q = h["discharge"]
def monthly(c):
    y, x = divmod(int(c), COLS); r = reg[y, x]; s = r.sum()
    return q[y, x] * 12 * r / s if s > 0 else np.full(12, q[y, x])
swing = []; md = []; ar = []
for k in o:
    l = L[k]
    qm = monthly(l["e0"])
    w = 4.8 * np.sqrt(max(l["outflow"], 1e-9))
    head = (np.maximum(qm, 0) / (1.7 * w)) ** (2 / 3)
    swing.append(head.max() - head.min()); md.append(l["volume"] / l["area"]); ar.append(l["area"])
swing = np.array(swing); md = np.array(md); ar = np.array(ar)
print("overflowing lakes seasonal weir-head swing m p50/p90/max", np.percentile(swing, [50, 90, 100]).round(2),
      " lakes with mean depth < swing:", (md < swing).sum(), f"({ar[md < swing].sum()/1e6:.1f} km2)")
# Terminal lake seasonal swing: monthly inflow from donors minus constant E-P
rec = h["receiver"].ravel().astype(np.int64); lake = h["lake"].ravel()
sw_t = []
for k in t:
    a, b = h["loff"][k], h["loff"][k + 1]
    members = set(h["lcel"][a:b].tolist())
    inflow = np.zeros(12)
    for c in members:
        y, x = divmod(c, COLS)
        for dy in (-1, 0, 1):
            for dx in (-1, 0, 1):
                yy, xx = y + dy, x + dx
                if 0 <= yy < ROWS and 0 <= xx < COLS:
                    d = yy * COLS + xx
                    if d not in members and rec[d] == c:
                        inflow += monthly(d)
    net = inflow - inflow.mean()
    cum = np.cumsum(net) * (365.2425 * 86400 / 12)
    sw_t.append((cum.max() - cum.min()) / max(L["area"][k], 1))
sw_t = np.array(sw_t)
print("terminal lakes stage swing from inflow seasonality only (m) p50/p90/max", np.percentile(sw_t, [50, 90, 100]).round(2),
      " vs their mean depth p50", np.median(L["volume"][t] / np.maximum(L["area"][t], 1)).round(2))
# Lake counts by depth class for wetland/permanent split proxies
allwet = np.flatnonzero(L["area"] > 0)
mdall = L["volume"][allwet] / L["area"][allwet]
print("wet water bodies by mean depth: <0.5 m", (mdall < 0.5).sum(), ", 0.5-2 m", ((mdall >= 0.5) & (mdall < 2)).sum(), ", >=2 m", (mdall >= 2).sum())
