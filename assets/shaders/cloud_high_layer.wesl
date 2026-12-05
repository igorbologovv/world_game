// Vertical optical depth of a thin ice sheet, from ice mixing ratio (g/kg).
// Small amounts occupy just the texture crests. More ice fills the gaps and
// leaves a continuous veil with finer streaks embedded in it.
fn cirrus_optical_depth(ice: f32, bands: f32, filaments: f32) -> f32 {
    let coverage = smoothstep(0.003, 0.28, ice);
    let veil = smoothstep(0.16, 0.50, ice);
    let shape = mix(bands, filaments, 0.46);
    let threshold = mix(0.67, 0.39, coverage);
    let wisps = smoothstep(threshold - 0.06, threshold + 0.12, shape);
    let thickness = clamp(0.68 * (ice - 0.003), 0.0, 0.23);
    return thickness * mix(wisps, 0.34 + 0.66 * wisps, veil);
}
