struct GroundFrame {
    view_proj: mat4x4<f32>,
    inverse_view_proj: mat4x4<f32>,
    eye: vec4<f32>,
}
@group(0) @binding(0) var<uniform> frame: GroundFrame;
