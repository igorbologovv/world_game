// Vertical optical depth of a thin ice sheet, from ice mixing ratio (g/kg).
// Small amounts occupy just the texture crests. More ice fills the gaps and
// leaves a continuous veil with finer streaks embedded in it.
fn cirrus_optical_depth(ice: f32, bands: f32, filaments: f32) -> f32 {
    let coverage = smoothstep(0.003, 0.14, ice);
    let veil = smoothstep(0.045, 0.22, ice);
    let shape = mix(bands, filaments, 0.38);
    let threshold = mix(0.68, 0.27, coverage);
    let wisps = smoothstep(threshold - 0.06, threshold + 0.12, shape);
    return min(2.2 * ice, 0.46) * mix(wisps, 0.56 + 0.44 * wisps, veil);
}
