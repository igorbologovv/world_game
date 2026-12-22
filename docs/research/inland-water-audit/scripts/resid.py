import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *
h = read_snapshot(); L = h["lakes"]
emerged = u8("emerged.u8"); imar = u8("initial_marine.u8")
o = np.flatnonzero((L["state"] == 2) & (L["area"] > 0))
tau = L["volume"][o] / np.maximum(L["outflow"][o], 1e-12) / 86400
print("overflowing residence time days p10/p50/p90", np.percentile(tau, [10, 50, 90]).round(2), " lakes tau<1 day:", (tau < 1).sum(), f"area {L['area'][o][tau<1].sum()/1e6:.1f} km2", " tau<30 d:", (tau < 30).sum(), f"area {L['area'][o][tau<30].sum()/1e6:.1f} km2")
md = L["volume"][o] / L["area"][o]
for lo, hi in [(0, 0.5), (0.5, 2), (2, 10), (10, 1e9)]:
    s = (md >= lo) & (md < hi)
    print(f"  mean depth [{lo},{hi}) m: {s.sum()} lakes, {L['area'][o][s].sum()/1e6:.1f} km2, residence p50 {np.median(tau[s]) if s.any() else 0:.1f} d")
# lakes by location: emerged/initially marine floor
fl = L["floor"].astype(np.int64); fy, fx = np.divmod(fl, COLS)
wet = L["area"] > 0
on_new = (imar[fy, fx] > 0) & wet
print("wet lakes with floor on initially-marine (deposited) land:", on_new.sum(), f"area {L['area'][on_new].sum()/1e6:.1f} km2 of {L['area'][wet].sum()/1e6:.1f};  mean depth p50 {np.median((L['volume']/np.maximum(L['area'],1))[on_new]):.2f} m")
fin = f32("final.f32"); land = ~h["marine"]
print("final land elevation share below 3 m:", (fin[land] < 3).mean().round(3), " below 1 m:", (fin[land] < 1).mean().round(3), " initially-marine land share:", (imar[land] > 0).mean().round(3))
