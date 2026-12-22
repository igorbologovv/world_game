import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hyd import *
h = read_snapshot(); L=h["lakes"]
land = ~h["marine"]; q = h["discharge"]; rec = h["receiver"].ravel().astype(np.int64)
inund = np.zeros(N, bool)
for i in range(len(L)):
    a,b = h["loff"][i], h["loff"][i+1]; c=h["lcel"][a:b].astype(np.int64); w=h["lwet"][a:b]; inund[c[w>0]]=True
sel = land.ravel() & ~inund & (q.ravel()>=10) & (rec!=NONE)
cy,cx = np.divmod(np.arange(N),COLS)
def step(c):
    r=rec[c]; ry,rx=divmod(int(r),COLS); return (rx-cx[c], ry-cy[c])
codes=[]
for c in np.flatnonzero(sel):
    r=rec[c]
    if r==NONE or not sel[r]: continue
    a=step(c); b=step(r)
    ang=np.degrees(np.arctan2(a[0]*b[1]-a[1]*b[0], a[0]*b[0]+a[1]*b[1]))
    codes.append(round(abs(ang)))
codes=np.array(codes); u,cn=np.unique(codes,return_counts=True)
print("lattice turning angles on drawn rivers:", dict(zip(u.tolist(),(cn/cn.sum()).round(3).tolist())))
# sinuosity at 2 km scale vs path: straight-line D8 chain
a_org = f32("area.f32").astype(np.float64); a_rec=h["area"].astype(np.float64)
rel = np.abs(a_org-a_rec)/np.maximum(a_rec,1)
m = land & (a_rec>1e6)
print("area.f32 vs recovered: cells A>1km2 with >1% diff:", (rel[m]>0.01).sum(), "of", m.sum(), "  median rel", np.median(rel[m]))
print(" area.f32 sample stats p50 (km2):", np.median(a_org[m])/1e6, " recovered p50:", np.median(a_rec[m])/1e6)
