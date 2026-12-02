fn segment_visible(item: Cylinder, plant: Placement) -> bool {
    if frame.flags.x == 0u {
        return true;
    }
    let a = world(item.start.xyz, plant);
    let b = world(item.end.xyz, plant);
    let center = vec4((a + b) * 0.5, 1.);
    let radius = length(a - b) * 0.5 + max(item.start.w, item.end.w) * plant.offset.w + 0.13;
    for (var i = 0u; i < 5u; i++) {
        if dot(center, frame.planes[i]) < -radius {
            return false;
        }
    }
    return true;
}
