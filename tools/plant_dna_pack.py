"""Pack the offline Plant DNA JSON files for direct GPU cache reconstruction."""
import argparse
import json
import math
from pathlib import Path
import struct
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
def color(value):
    return [*value[:3],1.] if isinstance(value,list) and len(value)>=3 and isinstance(value[0],(int,float)) else [.13,.32,.07,1.]
def section(s,blade):
    c=s.get("color")
    colors=[color(c)]*4
    if blade and isinstance(c,list) and len(c)==3:
        colors=[color(x) for x in c]+[color(c[-1])]
    elif len(s.get("ring_colors",[]))==4:
        colors=[color(x) for x in s["ring_colors"]]
    return np.array([s["center"]+[s.get("radius",0.)],
                     s["left" if blade else "axis_u"]+[0.],
                     s["right" if blade else "axis_v"]+[0.],*colors],dtype=np.float64)
def point(e,q,kind):
    if kind==2:
        s=q*2-1
        return abs(s)*(e[1,:3] if s<0 else e[2,:3])
    x,y=math.cos(q*math.tau),math.sin(q*math.tau)
    if kind==1:
        v=abs(x)+abs(y); x,y=x/v,y/v
    return e[0,3]*(x*e[1,:3]+y*e[2,:3])
def evaluate(a,b,k,t,q):
    if k==3:
        return a[0,:3]+t*point(a,q,0)
    return (1-t)*(a[0,:3]+point(a,q,k))+t*(b[0,:3]+point(b,q,k))
def area(a,b,k):
    # Numerical quadrature on the analytic surface, not a runtime mesh.
    result=0.
    for t in (np.arange(4)+.5)/4:
        for q in (np.arange(16)+.5)/16:
            dt=(evaluate(a,b,k,t+.0001,q)-evaluate(a,b,k,t-.0001,q))/.0002
            dq=(evaluate(a,b,k,t,q+.0001)-evaluate(a,b,k,t,q-.0001))/.0002
            result+=np.linalg.norm(np.cross(dt,dq))/64
    return float(result)
def pack(data,spacing):
    if data["unsupported"]:
        raise ValueError("refusing incomplete DNA recipe")
    spans=[]
    lo=np.full(3,np.inf);hi=np.full(3,-np.inf)
    def add(a,b,k,side=0):
        nonlocal lo,hi
        weight=area(a,b,k)
        if not math.isfinite(weight):
            raise ValueError("invalid surface area")
        if weight<=1e-14:
            return
        spans.append((a,b,k,side,weight))
        for e in (a,b):
            delta=np.maximum(abs(e[1,:3]),abs(e[2,:3])) if k==2 else np.full(3,e[0,3])
            lo=np.minimum(lo,e[0,:3]-delta)
            hi=np.maximum(hi,e[0,:3]+delta)
    for p in data["parts"]:
        blade=p["kind"]=="blade"
        k=2 if blade else (1 if p.get("cross_section")=="polygon4" else 0)
        rows=p["sections"]
        for a,b in zip(rows,rows[1:]):
            add(section(a,blade),section(b,blade),k)
            if blade and p.get("closed"):
                add(section(a["underside"],True),section(b["underside"],True),2,1)
        if not blade:
            for i,(cap,s) in enumerate(zip(p.get("caps",[False,False]),[rows[0],rows[-1]])):
                if cap and s["radius"]>0:
                    e=section(s,False);add(e,e,3,i)
    total=sum(s[-1] for s in spans)
    if not spans or len(spans)>100000 or total<=0:
        raise ValueError("empty or oversized recipe")
    count=min(262144,max(512,math.ceil(total/(spacing*spacing))))
    extent=np.maximum(hi-lo,1e-6)
    out=bytearray(struct.pack("<4sIIf3f3f",b"PDN1",len(spans),count,total,*lo,*extent))
    cumulative=0.;last=0
    for i,(a,b,k,side,w) in enumerate(spans):
        cumulative+=w
        rank=min(16777216-(len(spans)-i-1),max(last+1,round(cumulative/total*16777216)))
        if i==len(spans)-1:
            rank=16777216
        last=rank
        out.extend(struct.pack("<56f8I",*a.ravel(),*b.ravel(),rank,0,0,0,k,side,0,0))
    return out,count,len(spans)
def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--dir",type=Path,default=ROOT/"target/colibri-plant-dna")
    p.add_argument("--spacing",type=float,default=.002)
    a=p.parse_args()
    if not .0005<=a.spacing<=.02:
        p.error("spacing must be between .0005 and .02 metres")
    paths=sorted(a.dir.glob("*.dna.json"))
    if not paths:
        p.error("no DNA JSON files; run plant_dna_compile.py --all")
    for path in paths:
        data=json.loads(path.read_text())
        if data.get("format")!="colibri-plant-dna-v1":
            raise ValueError("unsupported DNA JSON")
        packed,count,n=pack(data,a.spacing)
        out=path.with_suffix(".bin")
        out.write_bytes(packed)
        print(f"{out.name}: {n} spans, {len(packed)} DNA bytes, {count} maximum points")
if __name__=="__main__":
    main()
