struct Globals {
    clip: mat4x4<f32>,
    eye: vec4<f32>,
    dimensions: vec4<f32>,
    ground: vec4<f32>,
    flags: vec4<u32>,
}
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
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage,read> spans: array<Span>;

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
fn locate(i:u32)->u32{
    var lo=0u;
    var hi=g.flags.x;
    loop {
        if lo>=hi {break;}
        let m=lo+(hi-lo)/2u;
        let e=spans[m].grid;
        if i>=e.x+e.y {lo=m+1u;} else {hi=m;}
    }
    return min(lo,g.flags.x-1u);
}
struct Out {
    @builtin(position) clip:vec4<f32>,
    @location(0) uv:vec2<f32>,
    @location(1) @interpolate(flat) normal:vec3<f32>,
    @location(2) @interpolate(flat) color:vec3<f32>,
}
@vertex
fn plant_vs(@builtin(vertex_index) vertex:u32,@builtin(instance_index) index:u32)->Out{
    let s=spans[locate(index)];
    let local=index-s.grid.x;
    let nx=f32(s.grid.z);
    let ny=f32(s.grid.w);
    let t=(f32(local/s.grid.w)+0.5)/nx;
    let q=(f32(local%s.grid.w)+0.5)/ny;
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
    var clip=g.clip*vec4<f32>(p,1.0);
    let next_t=position(s,min(t+0.5/nx,1.0),q)-position(s,max(t-0.5/nx,0.0),q);
    let next_q=position(s,t,min(q+0.5/ny,1.0))-position(s,t,max(q-0.5/ny,0.0));
    let px_per_world=g.dimensions.z/max(clip.w,0.00001);
    var radius=clamp(0.57*length(vec2<f32>(length(next_t),length(next_q)))*px_per_world,0.8,5.0);
    if g.flags.y==1u {radius=0.85;}
    let uv=vec2<f32>(f32(vertex&1u),f32(vertex>>1u))*2.0-1.0;
    clip=vec4<f32>(clip.xy+uv*radius*2.0/g.dimensions.xy*clip.w,clip.zw);
    return Out(clip,uv,n,c);
}
@fragment
fn plant_fs(i:Out)->@location(0) vec4<f32>{
    if dot(i.uv,i.uv)>1.0 {discard;}
    let n=normalize(i.normal);
    if g.flags.y==2u {return vec4<f32>(n*0.5+0.5,1.0);}
    let sun=normalize(vec3<f32>(0.46,0.83,0.32));
    let light=0.45+0.55*abs(dot(n,sun));
    return vec4<f32>(i.color*light,1.0);
}
struct GroundOut {
    @builtin(position) clip:vec4<f32>,
    @location(0) p:vec2<f32>,
}
@vertex
fn ground_vs(@builtin(vertex_index) i:u32)->GroundOut{
    let corners=array<vec2<f32>,6>(vec2<f32>(-1.0,-1.0),vec2<f32>(1.0,-1.0),vec2<f32>(-1.0,1.0),vec2<f32>(-1.0,1.0),vec2<f32>(1.0,-1.0),vec2<f32>(1.0,1.0));
    let q=corners[i]*g.ground.w*3.0+g.ground.xz;
    return GroundOut(g.clip*vec4<f32>(q.x,g.ground.y,q.y,1.0),q);
}
@fragment
fn ground_fs(i:GroundOut)->@location(0) vec4<f32>{
    let uv=(i.p-g.ground.xz)/g.ground.w;
    let shade=0.65+0.35*smoothstep(0.0,0.8,length(uv));
    return vec4<f32>(vec3<f32>(0.11,0.12,0.085)*shade,1.0);
}
fn srgb_to_linear(c:vec3<f32>)->vec3<f32>{
    return select(c/12.92,pow((c+0.055)/1.055,vec3<f32>(2.4)),c>vec3<f32>(0.04045));
}
