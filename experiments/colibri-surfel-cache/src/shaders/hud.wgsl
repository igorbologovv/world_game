struct Item { rect: vec4<f32>, data: vec4<u32> }
struct HudOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) data: vec4<u32>,
}
@group(1) @binding(0) var<storage,read> items: array<Item>;
@vertex
fn hud_vs(@builtin(vertex_index) corner:u32,@builtin(instance_index) index:u32) -> HudOut {
    let item = items[index];
    let uv = vec2<f32>(f32(corner&1u),f32(corner>>1u));
    let px = item.rect.xy + uv*item.rect.zw;
    let point = px/g.dimensions.xy * vec2<f32>(2.0,-2.0) + vec2<f32>(-1.0,1.0);
    return HudOut(vec4<f32>(point,0.0,1.0),uv,item.data);
}
@fragment
fn hud_fs(i: HudOut) -> @location(0) vec4<f32> {
    if i.data.w==0u {
        let q = min(vec2<u32>(i.uv*vec2<f32>(5.0,7.0)),vec2<u32>(4u,6u));
        let lit_bit = select((i.data.x>>(5u*q.y+4u-q.x))&1u,(i.data.y>>(4u-q.x))&1u,q.y==6u);
        if lit_bit==0u { discard; }
    }
    let c = unpack4x8unorm(i.data.z);
    return vec4<f32>(srgb_to_linear(c.rgb),c.a);
}
