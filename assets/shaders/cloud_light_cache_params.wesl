// Shared layout for three directional optical-depth prefix volumes.
struct LightFrame {
    origin: vec4<f32>,
    axis_x: vec4<f32>,
    axis_y: vec4<f32>,
    axis_z: vec4<f32>,
}

struct LightCacheParams {
    frames: array<LightFrame, 3>,
    box_size: vec4<f32>,
    config: vec4<u32>,
}
