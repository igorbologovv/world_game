"""Fit static plant GLB components to Tube and Blade control profiles.

V1 recognizes indexed ring strips (including capped stems), indexed three-point
blade sections (including closed succulent blades), four-sided spindles,
and the original tree converter's open swept tubes. It does
not infer arbitrary leaf boundaries from photographs or fused meshes.
"""
import argparse
import hashlib
import itertools
import json
from pathlib import Path
import sys

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components
from scipy.spatial import cKDTree

sys.path.insert(0, str(Path(__file__).resolve().parent / "parametric_trees"))
from source import Primitive, load_glb, sweep_geometry

ROOT = Path(__file__).resolve().parents[1]
LIBRARY = ROOT / "assets/models/vegetation/procedural_plants"

def norm(v):
    n = np.linalg.norm(v)
    return v / n if n > 1e-12 else np.zeros_like(v)

def lists(a):
    return np.asarray(a).round(8).tolist()

def signature(faces):
    return sorted(tuple(sorted(map(int, f))) for f in faces)

def components(p):
    # Preserve separate authored parts even if they touch at a stem joint.
    # An external asset that duplicates every face vertex may require welding.
    edges = p.faces[:, [[0, 1], [1, 2], [2, 0]]].reshape(-1, 2)
    graph = coo_matrix((np.ones(len(edges)), (edges[:,0], edges[:,1])),
                       shape=(len(p.positions), len(p.positions))).tocsr()
    _, labels = connected_components(graph, directed=False)
    for label in np.unique(labels[p.faces[:,0]]):
        faces = p.faces[labels[p.faces[:,0]] == label]
        ids, inverse = np.unique(faces, return_inverse=True)
        yield Primitive(p.reference, p.positions[ids], inverse.reshape(-1,3),
                        None if p.uv is None else p.uv[ids], 0,
                        None if p.colors is None else p.colors[ids])

def color_at(p, ids):
    if p.colors is None:
        return None
    return lists(np.mean(p.colors[np.asarray(ids)], axis=0))

def tube_faces(rings, sides, caps):
    out = []
    for row in range(rings-1):
        for j in range(sides):
            a = row*sides+j
            b = row*sides+(j+1)%sides
            out.extend([(a,b,a+sides),(b,b+sides,a+sides)])
    if caps:
        top = (rings-1)*sides
        out.extend((0,j+1,j) for j in range(1,sides-1))
        out.extend((top,top+j,top+j+1) for j in range(1,sides-1))
    return out

def tube_controls(p, rings, sides, caps, tolerance):
    ids = np.arange(len(p.positions)).reshape(rings,sides)
    rows = p.positions[ids]
    centers = rows.mean(axis=1)
    radial = rows-centers[:,None,:]
    radii = np.linalg.norm(radial,axis=2).mean(axis=1)
    if np.min(radii) <= tolerance or np.min(np.linalg.norm(np.diff(centers,axis=0),axis=1)) <= tolerance:
        return None
    controls = []
    for i, (c,r,v) in enumerate(zip(centers,radii,radial)):
        _, singular, vh = np.linalg.svd(v,full_matrices=False)
        if singular[1] < r*.75 or singular[2] > singular[1]*.15:
            return None
        e = norm(v[0])
        f = norm(v[1]-e*np.dot(v[1],e))
        if np.linalg.norm(f)<.5:
            return None
        angle = np.arange(sides)*2*np.pi/sides
        predicted = c+r*(np.cos(angle)[:,None]*e+np.sin(angle)[:,None]*f)
        if np.max(np.linalg.norm(predicted-rows[i],axis=1))>max(tolerance,r*.15):
            return None
        controls.append({"center":lists(c),"radius":float(r),"axis_u":lists(e),"axis_v":lists(f),
                         "color":color_at(p,ids[i])})
    return {"kind":"tube","fit":"indexed_ring_strip","caps":[caps,caps],"sections":controls}

def blade_rows(n):
    for first,last in itertools.product((1,3), repeat=2):
        if n<first+last or (n-first-last)%3:
            continue
        widths = [first]+[3]*((n-first-last)//3)+[last]
        if len(widths)<2 or max(widths)<3:
            continue
        start=0
        rows=[]
        for w in widths:
            rows.append([start]*3 if w==1 else list(range(start,start+3)))
            start+=w
        yield rows

def blade_faces(rows):
    faces=[]
    for a,b in zip(rows,rows[1:]):
        for i in range(2):
            if a[i]!=a[i+1]:
                faces.append((a[i],a[i+1],b[i]))
            if b[i]!=b[i+1]:
                faces.append((a[i+1],b[i+1],b[i]))
    return faces

def blade_controls(p, rows, tolerance):
    sections=[]
    previous=None
    for ids in rows:
        l,m,r=p.positions[ids]
        w=np.linalg.norm(r-l)*.5
        e=norm(r-l) if w>tolerance else np.zeros(3)
        if w>tolerance:
            if previous is not None and np.dot(e,previous)<0:
                return None
            previous=e
        # The two signed linear half-sections meet at the raised midrib.
        # Store independent edge vectors: asymmetric width and fold survive.
        sections.append({"center":lists(m),"left":lists(l-m),"right":lists(r-m),
                         "color":[color_at(p,[i]) for i in ids]})
    if np.linalg.norm(p.positions[rows[-1][1]]-p.positions[rows[0][1]])<=tolerance:
        return None
    return {"kind":"blade","fit":"indexed_blade_strip","sections":sections}

def bud_controls(p, tolerance):
    if len(p.positions)!=6 or len(p.faces)!=8:
        return None
    faces=[]
    for i in range(4):
        a,b=i+2,(i+1)%4+2
        faces.extend(((0,b,a),(a,b,1)))
    if signature(p.faces)!=signature(faces):
        return None
    points=p.positions
    c=points[2:].mean(axis=0)
    radial=points[2:]-c
    r=float(np.linalg.norm(radial,axis=1).mean())
    if r<=tolerance or np.linalg.norm(points[1]-points[0])<=tolerance:
        return None
    e=norm(radial[0])
    f=norm(radial[1])
    predicted=r*np.array([e,f,-e,-f])
    if abs(np.dot(e,f))>.1 or np.max(np.linalg.norm(predicted-radial,axis=1))>max(tolerance,r*.1):
        return None
    sections=[]
    for center,radius,ids in [(points[0],0,[0]),(c,r,[2,3,4,5]),(points[1],0,[1])]:
        section={"center":lists(center),"radius":radius,"axis_u":lists(e),"axis_v":lists(f),
                 "color":color_at(p,ids)}
        if len(ids)==4:
            section["ring_colors"]=[color_at(p,[i]) for i in ids]
        sections.append(section)
    return {"kind":"tube","fit":"indexed_spindle","caps":[False,False],
            "cross_section":"polygon4","sections":sections}

def closed_blade_controls(p, sig, tolerance):
    n=len(p.positions)
    for upper in range(5,n):
        for rows in blade_rows(upper):
            wide=[row for row in rows if row[0]!=row[2]]
            if upper+len(wide)!=n:
                continue
            faces=blade_faces(rows)
            underside={i:i for i in range(upper)}
            for i,row in enumerate(wide):
                underside[row[1]]=upper+i
            shell=faces+[(underside[a],underside[c],underside[b]) for a,b,c in faces]
            if sig!=signature(shell):
                continue
            result=blade_controls(p,rows,tolerance)
            if result is None:
                continue
            result["fit"]="indexed_closed_blade"
            result["closed"]=True
            for row,section in zip(rows,result["sections"]):
                l,m,r=row
                k=underside[m]
                section["underside"]={"center":lists(p.positions[k]),
                    "left":lists(p.positions[l]-p.positions[k]),
                    "right":lists(p.positions[r]-p.positions[k]),
                    "color":[color_at(p,[i]) for i in (l,k,r)]}
            return result
    return None

def fit(p, tolerance):
    n=len(p.positions)
    sig=signature(p.faces)
    for sides in range(3,min(32,n//2)+1):
        if n%sides:
            continue
        rings=n//sides
        for caps in (False,True):
            if len(p.faces)!=2*(rings-1)*sides+int(caps)*2*(sides-2):
                continue
            if sig==signature(tube_faces(rings,sides,caps)):
                result=tube_controls(p,rings,sides,caps,tolerance)
                if result is not None:
                    return result
    for rows in blade_rows(n):
        if sig==signature(blade_faces(rows)):
            result=blade_controls(p,rows,tolerance)
            if result is not None:
                return result
    bud=bud_controls(p,tolerance)
    if bud is not None:
        return bud
    closed=closed_blade_controls(p,sig,tolerance)
    if closed is not None:
        return closed
    # General open annular strips (independent of vertex order).
    try:
        sweeps=sweep_geometry(p,tolerance)
    except (ValueError,IndexError,TypeError):
        sweeps=None
    if sweeps and len(sweeps)==1:
        s=sweeps[0]
        sections=[]
        for center,radius,ring in zip(s.centers,s.radii,s.rings):
            _,_,vh=np.linalg.svd(ring-center,full_matrices=False)
            e=norm(ring[0]-center)
            f=norm(np.cross(vh[-1],e))
            if sections and np.dot(f,sections[-1]["axis_v"])<0:
                f=-f
            sections.append({"center":lists(center),"radius":float(radius),
                             "axis_u":lists(e),"axis_v":lists(f),"color":color_at(p,np.arange(n))})
        return {"kind":"tube","fit":"open_annular_topology","caps":[False,False],"sections":sections}
    return None

def surface_samples(part, along=8, across=24):
    sections=part["sections"]
    out=[]
    for a,b in zip(sections,sections[1:]):
        for t in np.linspace(0,1,along):
            c=(1-t)*np.array(a["center"])+t*np.array(b["center"])
            if part["kind"]=="tube":
                # V1 linear interpolation of two rings, not the native
                # spline evaluator. End frames are preserved in the recipe.
                for angle in np.linspace(0,2*np.pi,across,endpoint=False):
                    def radial(q):
                        x,y=np.cos(angle),np.sin(angle)
                        if part.get("cross_section")=="polygon4":
                            scale=abs(x)+abs(y)
                            x,y=x/scale,y/scale
                        return q["radius"]*(x*np.array(q["axis_u"])+y*np.array(q["axis_v"]))
                    out.append(c+(1-t)*radial(a)+t*radial(b))
            else:
                for s in np.linspace(-1,1,across+1):
                    edge="left" if s<0 else "right"
                    out.append(c+abs(s)*((1-t)*np.array(a[edge])+t*np.array(b[edge])))
                    if part.get("closed"):
                        aa,bb=a["underside"],b["underside"]
                        cc=(1-t)*np.array(aa["center"])+t*np.array(bb["center"])
                        out.append(cc+abs(s)*((1-t)*np.array(aa[edge])+t*np.array(bb[edge])))
    if part["kind"]=="tube":
        for cap,q in zip(part["caps"],[sections[0],sections[-1]]):
            if cap:
                for r in np.linspace(0,1,5):
                    for angle in np.linspace(0,2*np.pi,across,endpoint=False):
                        out.append(np.array(q["center"])+r*q["radius"]*(np.cos(angle)*np.array(q["axis_u"])+np.sin(angle)*np.array(q["axis_v"])))
    return np.asarray(out)

def error(p, part):
    # Deterministic dense probes of the input triangle surface. Distances
    # are sampled approximations, not a certified maximum or a pixel match.
    tri=p.positions[p.faces]
    weights=np.array([[i/8,j/8,1-(i+j)/8] for i in range(9) for j in range(9-i)])
    original=np.einsum("wa,fac->fwc",weights,tri).reshape(-1,3)
    fitted=surface_samples(part)
    a=cKDTree(fitted).query(original)[0]
    b=cKDTree(original).query(fitted)[0]
    return {"mean_m":float((a.mean()+b.mean())*.5),
            "source_p95_m":float(np.quantile(a,.95)),
            "fit_p95_m":float(np.quantile(b,.95))}

def compile_model(path):
    doc,wood,foliage=load_glb(path,[],allow_no_wood=True)
    parts=[]
    rejected=[]
    total=0
    for primitive in wood+foliage:
        for i,p in enumerate(components(primitive)):
            total+=len(p.faces)
            extent=float(np.linalg.norm(np.ptp(p.positions,axis=0)))
            tol=max(1e-8,extent*1e-6)
            result=fit(p,tol)
            identity={"source":p.reference,"component":i,"triangles":len(p.faces)}
            if result is None:
                rejected.append(identity | {"reason":"unsupported topology","bounds":lists([p.positions.min(axis=0),p.positions.max(axis=0)])})
                continue
            quality=error(p,result)
            parts.append(identity | result | {"sampled_error":quality})
    materials=doc.get("materials",[])
    return {"format":"colibri-plant-dna-v1","source":str(path),
            "source_sha256":hashlib.sha256(path.read_bytes()).hexdigest(),
            "coordinate_system":"glTF Y-up, metres; scene transforms applied",
            "materials":materials,"images":doc.get("images",[]),
            "textures":doc.get("textures",[]),
            "source_triangles":total,"represented_triangles":sum(p["triangles"] for p in parts),
            "parts":parts,"unsupported":rejected}

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input",type=Path,nargs="*",help="one or more static GLBs")
    parser.add_argument("--all",action="store_true",help="scan the 40 individual plant assets")
    parser.add_argument("--out",type=Path,default=ROOT/"target/colibri-plant-dna")
    args=parser.parse_args()
    paths=args.input+([p for p in sorted(LIBRARY.glob("*/*.glb")) if p.parent.name!="runtime"] if args.all else [])
    if not paths:
        parser.error("give GLB paths or --all")
    args.out.mkdir(parents=True,exist_ok=True)
    report=[]
    for path in paths:
        data=compile_model(path)
        dest=args.out/(path.stem+".dna.json")
        dest.write_text(json.dumps(data,indent=2,allow_nan=False)+"\n")
        count={kind:sum(p["kind"]==kind for p in data["parts"]) for kind in ("tube","blade")}
        row={"source":str(path),"output":str(dest),**count,"unsupported":len(data["unsupported"]),
             "represented_triangles":data["represented_triangles"],"source_triangles":data["source_triangles"]}
        report.append(row)
        print(json.dumps(row),flush=True)
    (args.out/"report.json").write_text(json.dumps(report,indent=2)+"\n")

if __name__=="__main__":
    main()
