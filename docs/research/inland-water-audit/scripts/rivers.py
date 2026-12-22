import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *

h = read_snapshot()
L = h["lakes"]
mean = f32("final.f32").astype(np.float64)
trough = f32("trough.f32").astype(np.float64)
frac = f32("channel_fraction.f32").astype(np.float64)
H = h["height"].astype(np.float64)
land = ~h["marine"]
q_rec = h["discharge"]
q_org = f32("discharge.f32").astype(np.float64)
r_org = u32("receiver.u32")
r_rec = h["receiver"]
area_c = f32("area.f32").astype(np.float64)
depth_saved = f32("flow_depth.f32").astype(np.float64)
vel_saved = f32("flow_velocity.f32").astype(np.float64)
hs_saved = f32("hydraulic_slope.f32").astype(np.float64)
head_saved = f32("head_slope.f32").astype(np.float64)
peak = f32("peak_month_discharge.f32").astype(np.float64)

# --- original vs recovered drainage
diff_r = (r_org != r_rec) & land
print("receiver differences on land:", diff_r.sum(), " discharge |diff| max", np.abs(q_org - q_rec)[land].max(),
      " rel>1% (Q>=1):", ((np.abs(q_org - q_rec) > 0.01 * q_rec) & (q_rec >= 1) & land).sum())
print("area.f32 vs recovered area: max rel diff (land, A>1e6):", (np.abs(area_c - h["area"]) / np.maximum(h["area"], 1))[land & (h["area"] > 1e6)].max())

# --- network extent by threshold
inund = np.zeros((ROWS, COLS), bool)
for i, l in enumerate(L):
    a, b = h["loff"][i], h["loff"][i + 1]
    c = h["lcel"][a:b].astype(np.int64); w = h["lwet"][a:b]
    y, x = np.divmod(c[w > 0], COLS); inund[y, x] = True
rec = r_rec.ravel().astype(np.int64)
valid = (rec != NONE) & land.ravel()
idx = np.arange(N)
ry, rx = np.divmod(np.where(valid, rec, 0), COLS)
cy, cx = np.divmod(idx, COLS)
dy = (ry - cy) * SPACING
dxm = (rx - cx) * SPACING * np.cos(np.radians(-18.5))
length = np.hypot(dy, dxm).reshape(ROWS, COLS)
river_cell = valid.reshape(ROWS, COLS) & ~inund
A_up = h["area"].astype(np.float64)
for label, sel in [("A>=0.1km2 (evolution channels)", A_up >= 1e5), ("Q>=0.1", q_rec >= 0.1), ("Q>=1", q_rec >= 1), ("Q>=10 (drawn)", q_rec >= 10), ("Q>=100", q_rec >= 100)]:
    s = sel & river_cell
    print(f"{label:34s} channel length {length[s].sum()/1e3:9.0f} km  cells {s.sum():7d}  density {length[s].sum()/1e3/(land.sum()*AREA.mean()/1e6):.3f} km/km2")
print("land area km2", (AREA[land]).sum() / 1e6, " runoff mm/yr mean", (h["runoff"][land] * AREA[land]).sum() / AREA[land].sum())
qs = q_rec[river_cell & (A_up >= 1e5)]
print("catchment area at Q=10 (median of cells with 9<Q<11) km2:", np.median(A_up[(q_rec > 9) & (q_rec < 11) & river_cell]) / 1e6)
print("catchment area at Q=1:", np.median(A_up[(q_rec > 0.9) & (q_rec < 1.1) & river_cell]) / 1e6)

# --- hydraulics of drawn rivers (Q>=10), mean flow
def manning_n(s):
    return np.minimum(0.03 + 0.35 * np.sqrt(np.maximum(s - 1e-3, 0)), 0.07)

sel = river_cell & (q_rec >= 10)
ws = np.where(h["marine"], 0.0, H)  # water surface of non-lake cells == floor
wsurf = np.where(inund, np.nan, H)
# head slope to receiver using the recovered water surface (lakes at stage)
stage_map = np.full((ROWS, COLS), np.nan)
for i, l in enumerate(L):
    a, b = h["loff"][i], h["loff"][i + 1]
    c = h["lcel"][a:b].astype(np.int64)
    y, x = np.divmod(c, COLS); stage_map[y, x] = l["stage"]
surface = np.where(h["marine"], 0.0, np.where(~np.isnan(stage_map) & (H < stage_map), stage_map, H))
rs = surface.ravel()[np.where(valid, rec, 0)].reshape(ROWS, COLS)
lmin = max(SPACING * 0.5, 1.0)
S = (surface - rs) / np.maximum(length, 1)
Sh = np.maximum(S, 1e-6)
n = manning_n(Sh)
Q = q_rec
w = 4.8 * np.sqrt(Q)
d = (Q * n / (w * np.sqrt(Sh))) ** 0.6
v = Q / (w * d)
Fr = v / np.sqrt(9.81 * d)
print("\nDrawn-river cells (Q>=10, not inundated):", sel.sum())
for name, arr in [("Q", Q), ("width", w), ("depth", d), ("velocity", v), ("slope", S), ("Froude", Fr), ("n", n)]:
    print(f"  {name:9s} p1/p10/p50/p90/p99/max", np.round(np.percentile(arr[sel], [1, 10, 50, 90, 99, 100]), 4))
print("  slope <= 1e-6 (clamped):", (S[sel] <= 1e-6).mean(), "  adverse (S<0):", (S[sel] < 0).mean())
print("  Froude>1 share:", (Fr[sel] > 1).mean(), " v>5 m/s:", (v[sel] > 5).mean())
print("  width/cell spacing p50/p99/max", np.percentile(w[sel] / SPACING, [50, 99, 100]))
# saved flow fields of the evolution step
ok = sel & (depth_saved > 0)
print("  saved flow_depth vs recomputed depth: median ratio", np.median(depth_saved[ok] / d[ok]), " p1/p99", np.percentile(depth_saved[ok] / d[ok], [1, 99]))

# Perched water: mean-flow water surface relative to the cell-mean (evolved) and interfluve ground
inter = mean + frac * trough
perch_mean = (H + d) - mean
perch_inter = (H + d) - inter
print("\nWater surface (floor + normal depth) minus cell-mean elevation, drawn rivers: p10/p50/p90/p99",
      np.round(np.percentile(perch_mean[sel], [10, 50, 90, 99]), 2), " share above cell mean:", (perch_mean[sel] > 0).mean())
print("  minus interfluve: p50/p90", np.round(np.percentile(perch_inter[sel], [50, 90]), 2), " share above interfluve:", (perch_inter[sel] > 0).mean())
print("  trough depth on drawn-river cells p10/p50/p90", np.round(np.percentile(trough[sel], [10, 50, 90]), 2), " channel fraction p50", np.median(frac[sel]))
tb = trough[sel] * (1 - frac[sel])
print("  mean - floor on drawn-river cells p10/p50/p90", np.round(np.percentile(tb, [10, 50, 90]), 2))

# Seasonal peaks: monthly discharge from regime; stage rise at peak month with fixed width
reg = h["regime"].astype(np.float64)
s = reg.sum(axis=2)
qmax = np.where(s > 0, Q * 12 * reg.max(axis=2) / np.maximum(s, 1), Q)
dpk = (qmax * n / (w * np.sqrt(Sh))) ** 0.6
print("\nPeak-month / mean Q on drawn rivers p10/p50/p90", np.round(np.percentile((qmax / np.maximum(Q, 1e-9))[sel], [10, 50, 90]), 2),
      " peak_month_discharge.f32 / Q median", np.median((peak / np.maximum(q_org, 1e-9))[sel]))
print("  Peak-month stage rise over mean p50/p90 (m)", np.round(np.percentile((dpk - d)[sel], [50, 90]), 2))
print("  share where peak-month water exceeds interfluve (overbank):", ((H + dpk) > inter)[sel].mean(), "  exceeds cell mean:", ((H + dpk) > mean)[sel].mean())

# Angularity of D8 paths: turning angles along the drawn network
dirs = np.arctan2(dy.reshape(ROWS, COLS), dxm.reshape(ROWS, COLS))
turn = []
for c in np.flatnonzero(sel.ravel()):
    r = rec[c]
    if r == NONE: continue
    ryy, rxx = divmod(int(r), COLS)
    if not sel[ryy, rxx]: continue
    a = np.degrees(dirs.ravel()[r] - dirs.ravel()[c])
    a = (a + 180) % 360 - 180
    turn.append(abs(a))
turn = np.array(turn)
print("\nTurning angle between consecutive D8 edges on drawn rivers: share 0°", (turn < 1).mean().round(3), " 45°", ((turn > 44) & (turn < 46)).mean().round(3),
      " 90°", ((turn > 89) & (turn < 91)).mean().round(3), " >90°", (turn > 91).mean().round(3))
diag = (np.abs(dy) > 1) & (np.abs(dxm) > 1)
print("Diagonal share of drawn edges:", diag.reshape(ROWS, COLS)[sel].mean().round(3))
wd = (w / d)[sel]
print("\nwidth/depth on drawn rivers p10/p50/p90", np.percentile(wd, [10, 50, 90]).round(1), " share w/d<10:", (wd < 10).mean().round(3), " (clamped-slope cells:", np.median(wd[(S[sel] <= 1e-6)]).round(1), ")")
sub = land & (H < np.nan_to_num(stage_map, nan=-1e9)) & (mean >= np.nan_to_num(stage_map, nan=-1e9))
print("cells inundated only in the subgrid trough (floor<stage<=mean):", sub.sum(), f"area {AREA[sub].sum()/1e6:.2f} km2, channel fraction p50 {np.median(frac[sub]):.3f}")
