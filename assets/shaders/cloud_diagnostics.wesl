struct CloudDebug {
    density: f32,
    optical: f32,
    direct: f32,
    view_samples: f32,
    sun_samples: f32,
}

fn diagnostic_color(mode: u32, values: CloudDebug, transmission: f32) -> vec4<f32> {
    let opacity = max(1.0 - transmission, 0.0001);
    switch mode {
        case 1u: {
            @if(CLOUD_REFERENCE_VOLUME && !CLOUD_DISNEY)
            let scale = 10.0;
            @if(CLOUD_DISNEY)
            let scale = 2.0;
            @if(!CLOUD_REFERENCE_VOLUME)
            let scale = 135.0;
            return vec4<f32>(vec3<f32>(saturate(values.density * scale)), 1.0);
        }
        case 2u: { return vec4<f32>(vec3<f32>(1.0 - exp(-0.2 * values.optical / opacity)), 1.0); }
        case 3u: { return vec4<f32>(vec3<f32>(values.direct / opacity), 1.0); }
        case 4u: { return vec4<f32>(vec3<f32>(transmission), 1.0); }
        case 6u: { return vec4<f32>(values.view_samples / 768.0, values.sun_samples / 4096.0, 0.0, 1.0); }
        default: { return vec4<f32>(0.0); }
    }
}

fn diagnostic_overlay(mode: u32) -> bool {
    return mode != 0u && mode != 5u;
}
