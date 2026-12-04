// GPU generation into the existing 16-byte plant point cache.
struct End {
    center: vec4<f32>,
    u: vec4<f32>,
    v: vec4<f32>,
    colors: array<vec4<f32>,4>,
}
struct Span {
    a: End,
    b: End,
    grid: vec4<u32>,
    flags: vec4<u32>,
}
struct Job { lo:vec4<f32>, extent:vec4<f32>, range:vec4<u32> }
@group(0) @binding(0) var<uniform> job:Job;
@group(0) @binding(1) var<storage,read> spans:array<Span>;
@group(0) @binding(2) var<storage,read_write> points:array<vec4<u32>>;
fn safe_normal(v:vec3<f32>,fallback:vec3<f32>)->vec3<f32>{
    if dot(v,v)<1e-20 {return fallback;}
    return normalize(v);
}
fn ring(e:End,q:f32,kind:u32)->vec3<f32>{
    let angle=q*6.28318530718;
    var x=cos(angle);
    var y=sin(angle);
    if kind==1u {
        let l=max(abs(x)+abs(y),1e-6);
        x=x/l;y=y/l;
    }
    return e.center.w*(e.u.xyz*x+e.v.xyz*y);
}
fn edge(e:End,q:f32)->vec3<f32>{
    let s=q*2.0-1.0;
    return abs(s)*select(e.v.xyz,e.u.xyz,s<0.0);
}
fn position(s:Span,t:f32,q:f32)->vec3<f32>{
    let kind=s.flags.x;
    if kind==3u {return s.a.center.xyz+t*ring(s.a,q,0u);}
    let c=mix(s.a.center.xyz,s.b.center.xyz,t);
    if kind==2u {return c+mix(edge(s.a,q),edge(s.b,q),t);}
    return c+mix(ring(s.a,q,kind),ring(s.b,q,kind),t);
}
fn section_color(e:End,q:f32,kind:u32)->vec3<f32>{
    if kind==2u {
        let x=q*2.0;
        if x<1.0 {return mix(e.colors[0].rgb,e.colors[1].rgb,x);}
        return mix(e.colors[1].rgb,e.colors[2].rgb,x-1.0);
    }
    let x=fract(q)*4.0;
    let a=u32(floor(x));
    return mix(e.colors[a].rgb,e.colors[(a+1u)%4u].rgb,fract(x));
}

fn locate(rank:u32)->u32 {
    var lo=0u;
    var hi=job.range.w;
    loop {
        if lo>=hi {break;}
        let m=lo+(hi-lo)/2u;
        if rank>=spans[m].grid.x {lo=m+1u;} else {hi=m;}
    }
    return min(lo,job.range.w-1u);
}
fn hash(x:u32)->u32 {
    var v=x;
    v=v^(v>>16u);v=v*0x7feb352du;
    v=v^(v>>15u);v=v*0x846ca68bu;
    return v^(v>>16u);
}
fn unit(x:u32)->f32 {return (f32(hash(x)>>8u)+0.5)/16777216.0;}
fn quant16(x:f32)->u32{return u32(round(clamp(x,0.0,1.0)*65535.0));}
@compute @workgroup_size(64)
fn reconstruct(@builtin(global_invocation_id) id:vec3<u32>){
    if id.x>=job.range.z{return;}
    let i=job.range.y+id.x;
    let s=spans[locate(reverseBits(i)>>8u)];
    let t=unit(i*0x9e3779b9u+17u);
    let q=unit(i*0x85ebca6bu+91u);
    let p=position(s,t,q);
    let da=position(s,min(t+0.001,1.0),q)-position(s,max(t-0.001,0.0),q);
    let db=position(s,t,min(q+0.001,1.0))-position(s,t,max(q-0.001,0.0));
    var n=safe_normal(cross(da,db),vec3<f32>(0.0,1.0,0.0));
    if s.flags.x<2u {
        let outward=p-mix(s.a.center.xyz,s.b.center.xyz,t);
        if dot(n,outward)<0.0 {n=-n;}
    } else if s.flags.x==3u {
        n=safe_normal(cross(s.a.u.xyz,s.a.v.xyz),n);
        if s.flags.y==0u {n=-n;}
    } else if s.flags.y==1u {n=-n;}
    let c=mix(section_color(s.a,q,s.flags.x),section_color(s.b,q,s.flags.x),t);
    let v=(p-job.lo.xyz)/job.extent.xyz;
    let x=quant16(v.x);let y=quant16(v.y);let z=quant16(v.z);
    // Destination offset and deterministic sample index are independent.
    points[job.range.x+id.x]=vec4<u32>(x|(y<<16u),z,
        pack4x8unorm(vec4<f32>(n*0.5+0.5,0.0)),pack4x8unorm(vec4<f32>(clamp(c,vec3<f32>(0.0),vec3<f32>(1.0)),1.0)));
}
