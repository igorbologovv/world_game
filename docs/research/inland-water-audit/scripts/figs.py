import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.colors import ListedColormap, BoundaryNorm, LinearSegmentedColormap
from matplotlib.patches import Patch

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
os.makedirs(OUT, exist_ok=True)
plt.rcParams.update({"font.size": 9, "text.color": "#191919", "axes.labelcolor": "#666666", "xtick.color": "#666666", "ytick.color": "#666666",
                     "axes.edgecolor": "#bbbbbb", "figure.facecolor": "#ffffff"})
h = read_snapshot(); L = h["lakes"]
mean = f32("final.f32").astype(np.float64); land = ~h["marine"]; H = h["height"].astype(np.float64)
stage = np.full((ROWS, COLS), np.nan); inund = np.zeros((ROWS, COLS), bool); A = AREA
for i, l in enumerate(L):
    a, b = h["loff"][i], h["loff"][i + 1]
    c = h["lcel"][a:b].astype(np.int64); w = h["lwet"][a:b]
    y, x = np.divmod(c, COLS); stage[y, x] = l["stage"]; inund[y[w > 0], x[w > 0]] = True
ys, xs = np.where(land); y0, y1, x0, x1 = ys.min() - 5, ys.max() + 5, xs.min() - 5, xs.max() + 5
# hillshade
gy, gx = np.gradient(np.where(land, mean, 0.0), SPACING)
hs = np.clip(0.6 + 0.4 * (-gx - gy) / np.sqrt(1 + gx ** 2 + gy ** 2) * 3, 0, 1)
base = np.where(land, 0.55 + 0.4 * hs, 1.0)

# Figure 1: lake depth classes (stage - drainage floor)
depth = np.where(inund, stage - H, np.nan)
cls = np.full(depth.shape, np.nan)
for k, (lo, hi) in enumerate([(0, 0.5), (0.5, 2), (2, 10), (10, 1e9)]):
    cls[(depth >= lo) & (depth < hi)] = k
cmap = ListedColormap(["#84b9f3", "#338ced", "#1b64be", "#0e3d7e"])
fig, ax = plt.subplots(figsize=(7.2, 6.6), dpi=150)
ax.imshow(base[y0:y1, x0:x1], cmap="gray", vmin=0, vmax=1, interpolation="nearest")
ax.imshow(cls[y0:y1, x0:x1], cmap=cmap, norm=BoundaryNorm([-0.5, 0.5, 1.5, 2.5, 3.5], 4), interpolation="nearest")
labels = ["< 0.5 m", "0.5–2 m", "2–10 m", "≥ 10 m"]
shares = [A[inund & (cls == k)].sum() / A[inund].sum() for k in range(4)]
ax.legend(handles=[Patch(color=cmap(k), label=f"{labels[k]}  ({shares[k]:.0%} of lake area)") for k in range(4)], loc="lower left", frameon=False, title="Water depth over drainage floor")
ax.set_title("island-ch6 k40-dt10000: solver lake depth (1,814 km² inundated)", loc="left")
ax.set_xticks([]); ax.set_yticks([])
fig.tight_layout(); fig.savefig(f"{OUT}/lake-depth-classes.png"); plt.close(fig)

# Figure 2: area-weighted depth histogram (log bins)
d = (stage - H)[inund]; w = A[inund] / 1e6
bins = np.logspace(-3, 3, 49)
fig, ax = plt.subplots(figsize=(7.2, 3.0), dpi=150)
ax.hist(np.clip(d, 1e-3, 999), bins=bins, weights=w, color="#257de0", edgecolor="#ffffff", linewidth=0.6)
ax.set_xscale("log"); ax.set_xlabel("water depth over drainage floor (m)"); ax.set_ylabel("inundated area (km²)")
ax.spines[["top", "right"]].set_visible(False); ax.grid(axis="y", color="#eeeeee"); ax.set_axisbelow(True)
ax.set_title("Lake depth is bimodal: 50% of inundated area is under 2 m, 25% is over 90 m", loc="left")
fig.tight_layout(); fig.savefig(f"{OUT}/lake-depth-histogram.png"); plt.close(fig)

# Figure 3: river water surface vs ground one channel width aside (fine LOD)
P = os.environ.get("AUDIT_PROBE", "probe") + "/rivers.csv"
rows = np.array([[float(x) for x in l.split(",")] for l in open(P) if not l.startswith("#")])
water = rows[:, 4]; lake = rows[:, 8]
gl = np.fmin(rows[:, 16], rows[:, 17])  # fp 0.65, +-w
perch = water - gl
pts = []
centre = None
# vertex positions: recompute from cell id (approximate at cell centre)
cell = rows[:, 7].astype(np.int64)
vy, vx = np.divmod(cell, COLS)
ok = (lake < 0) & np.isfinite(perch) & (cell >= 0)
cm = LinearSegmentedColormap.from_list("div", ["#1b64be", "#efefef", "#ec4647"])
fig, ax = plt.subplots(figsize=(7.2, 6.6), dpi=150)
ax.imshow(base[y0:y1, x0:x1], cmap="gray", vmin=0, vmax=1, interpolation="nearest")
ax.imshow(np.where(inund, 1.0, np.nan)[y0:y1, x0:x1], cmap=ListedColormap(["#b6d5f8"]), interpolation="nearest")
sc = ax.scatter(vx[ok] - x0, vy[ok] - y0, c=np.clip(perch[ok], -10, 10), cmap=cm, vmin=-10, vmax=10, s=3, linewidths=0)
cb = fig.colorbar(sc, ax=ax, shrink=0.6, pad=0.01); cb.set_label("water surface − lower ground at ±1 channel width (m)")
ax.set_title(f"Rendered rivers (Q ≥ 10 m³/s): red = water above adjacent ground ({np.mean(perch[ok] > 0.5):.0%} > 0.5 m)", loc="left")
ax.set_xticks([]); ax.set_yticks([])
fig.tight_layout(); fig.savefig(f"{OUT}/river-perching.png"); plt.close(fig)
print("ok", shares)
