//! Spatial point generation for a procedural ocean on a curved planet.

use std::{collections::HashMap, error::Error, mem::size_of};

use bytemuck::{Pod, Zeroable};
use glam::DVec3;
use wgpu::util::DeviceExt;

use crate::PipelineKey;

const TILE: u32 = 8;
// Must match ORBIT_OCEAN_ALTITUDE in ocean.wgsl.
const ORBIT_OCEAN_ALTITUDE: f64 = 12_000.0;
const SURFACE: &str = include_str!("ocean.wgsl");
const DRAW: &str = include_str!("ocean_present.wgsl");
const ORBIT_DRAW: &str = include_str!("ocean_orbit.wgsl");

/// Sea-relative seabed elevation and connected-ocean coverage per texel.
pub struct Bathymetry<'a> {
    /// Texture dimensions in texels.
    pub size: [u32; 2],
    /// Row-major pairs of bed elevation in meters and mask in [0, 1].
    pub texels: &'a [[f32; 2]],
}

/// Tangent frame of two stacked square coastal grids, finer tier first.
#[derive(Clone, Copy)]
pub struct ShelfFrame {
    /// Planet-space position of the center texel at mean sea level.
    pub anchor: [f64; 3],
    /// Direction of increasing column.
    pub east: [f32; 3],
    /// Direction of increasing row.
    pub north: [f32; 3],
    /// Texel spacing in meters for the two grids.
    pub steps: [f32; 2],
}

/// Perspective projection and planetary inputs for one ocean view.
pub struct OceanView {
    /// Unrounded planet-space camera position in meters.
    pub eye: [f64; 3],
    /// Mean sea-level radius in meters.
    pub radius: f64,
    /// Camera forward direction in planet-space axes.
    pub forward: [f32; 3],
    /// Camera right direction in planet-space axes.
    pub right: [f32; 3],
    /// Camera up direction in planet-space axes.
    pub up: [f32; 3],
    /// Physical viewport dimensions.
    pub size: [u32; 2],
    /// Physical viewport offset into the scene attachments.
    pub origin: [u32; 2],
    /// Depth range used when composing into the scene attachment.
    pub depth_range: [f32; 2],
    /// X and Y projection scales, followed by the two perspective offsets.
    pub projection: [f32; 4],
    /// Near distance of the infinite reverse-Z projection.
    pub near: f32,
    /// Direction from the planet surface to the sun.
    pub sun: [f32; 3],
    /// Linear exposure relative to the reference scene.
    pub exposure: f32,
    /// Prevailing direction of wave travel.
    pub wind: [f64; 3],
    /// Radial axis of the storm's fixed directional wave spectrum.
    pub wave_up: [f64; 3],
    /// Elapsed simulation time in seconds.
    pub time: f64,
    /// Offshore storm amplitude multiplier.
    pub storm: f32,
    /// Warp coefficient of the host cube-sphere mapping.
    pub cube_warp: f32,
    /// Baked-UV offset before source texel conversion.
    pub atlas_uv_offset: f32,
    /// Present when the local coastal grids are resident.
    pub shelf: Option<ShelfFrame>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Wave {
    direction: [f32; 4],
    phase: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    viewport: [u32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    projection: [f32; 4],
    radial: [f32; 4],
    sea: [f32; 4],
    optics: [f32; 4],
    sun: [f32; 4],
    wind: [f32; 4],
    wave_side: [f32; 4],
    shelf_origin: [f32; 4],
    shelf_east: [f32; 4],
    shelf_north: [f32; 4],
    waves: [Wave; 16],
    physics_origin: [f32; 4],
    physics_east: [f32; 4],
    physics_north: [f32; 4],
    physics_up: [f32; 4],
}

fn direction_and_w(v: [f32; 3], w: f32) -> [f32; 4] {
    [v[0], v[1], v[2], w]
}

impl Params {
    fn new(view: &OceanView, angular_count: u32, water_mode: u32) -> Self {
        let eye = DVec3::from_array(view.eye);
        let wind = DVec3::from_array(view.wind).normalize_or_zero();
        let side = DVec3::from_array(view.wave_up)
            .cross(wind)
            .normalize_or_zero();
        // Sum the individual variances A²/2. Four standard deviations give Hs ≈ 5 m.
        // Four irregular directional bands: swell, wind sea, short gravity
        // waves and optical ripples. Keep the older modes' spectrum intact.
        let (wavelengths, heights, headings, phases): ([f64; 16], [f32; 16], [f64; 16], [f64; 16]) =
            if water_mode == 4 {
                ([126.0, 93.0, 61.0, 44.0, 26.0, 17.0, 12.7, 8.6, 5.1, 3.3, 2.1, 1.3, 0.82, 0.48, 0.26, 0.14],
                 [0.97, 0.80, 0.65, 0.52, 0.42, 0.29, 0.18, 0.12, 0.075, 0.045, 0.026, 0.014, 0.009, 0.0045, 0.002, 0.001],
                 [-0.17, 0.24, -0.42, 0.09, 0.31, -0.66, 0.79, -0.31, 1.04, -0.91, 0.55, -1.19, 0.17, 1.21, -0.42, -1.01],
                 [0.4, 3.2, 1.7, 5.2, 1.1, 4.4, 1.9, 3.1, 5.7, 0.8, 2.3, 4.8, 1.3, 5.1, 3.7, 2.6])
            } else {
                ([132.0, 97.0, 68.0, 46.0, 31.0, 19.0, 8.0, 3.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
                 [1.12, 1.02, 0.86, 0.72, 0.55, 0.39, 0.20, 0.09, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                 [-0.26, 0.14, 0.42, -0.55, 0.78, -0.88, 1.03, -1.11, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                 [0.4, 3.2, 1.7, 5.2, 1.1, 4.4, 1.9, 3.1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
            };
        let waves = std::array::from_fn(|i| {
            let (sin, cos) = headings[i].sin_cos();
            let direction = wind * cos + side * sin;
            let k = std::f64::consts::TAU / wavelengths[i];
            let omega = (9.81 * k + if water_mode == 4 { 0.000073 * k * k * k } else { 0.0 }).sqrt();
            let phase = (k * direction.dot(eye) - omega * view.time + phases[i])
                .rem_euclid(std::f64::consts::TAU) as f32;
            Wave {
                direction: direction_and_w(direction.as_vec3().to_array(), k as f32),
                phase: [heights[i] * view.storm, phase, omega as f32, 0.0],
            }
        });
        let (shelf_origin, shelf_east, shelf_north) =
            view.shelf.map_or(([0.0; 4], [0.0; 4], [0.0; 4]), |shelf| {
                (
                    direction_and_w(
                        (DVec3::from_array(shelf.anchor) - eye).as_vec3().to_array(),
                        1.0,
                    ),
                    direction_and_w(shelf.east, shelf.steps[0]),
                    direction_and_w(shelf.north, shelf.steps[1]),
                )
            });
        Self {
            viewport: [view.size[0], view.size[1], view.origin[0], view.origin[1]],
            forward: direction_and_w(view.forward, view.near),
            right: direction_and_w(view.right, view.depth_range[0]),
            up: direction_and_w(view.up, (view.depth_range[1] - view.depth_range[0]).recip()),
            projection: view.projection,
            radial: direction_and_w(
                eye.normalize_or_zero().as_vec3().to_array(),
                (eye.length() - view.radius) as f32,
            ),
            sea: [
                view.radius as f32,
                view.cube_warp,
                view.atlas_uv_offset,
                view.time.rem_euclid(4096.0) as f32,
            ],
            optics: [
                view.exposure,
                view.storm,
                eye.dot(wind).rem_euclid(4096.0) as f32,
                eye.dot(side).rem_euclid(4096.0) as f32,
            ],
            sun: direction_and_w(view.sun, water_mode as f32),
            // Additional suspended-particle extinction in inverse meters.
            // Reuse the unused fourth component; zero preserves old optics.
            wind: direction_and_w(wind.as_vec3().to_array(), if water_mode == 4 {
                std::env::var("IGOR_WATER_TURBIDITY").ok()
                    .and_then(|value| value.parse::<f32>().ok())
                    .filter(|value| value.is_finite())
                    .unwrap_or(0.065).clamp(0.0, 0.5)
            } else { 0.0 }),
            wave_side: direction_and_w(side.as_vec3().to_array(), angular_count as f32),
            shelf_origin,
            shelf_east,
            shelf_north,
            waves,
            physics_origin: [0.0; 4],
            physics_east: [0.0; 4],
            physics_north: [0.0; 4],
            physics_up: [0.0; 4],
        }
    }
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn bathymetry(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    data: Bathymetry<'_>,
) -> wgpu::TextureView {
    let t = texture(
        device,
        "Igor seabed",
        data.size,
        wgpu::TextureFormat::Rg32Float,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    queue.write_texture(
        t.as_image_copy(),
        bytemuck::cast_slice(data.texels),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(data.size[0] * 8),
            rows_per_image: None,
        },
        t.size(),
    );
    t.create_view(&Default::default())
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

fn bind(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}

fn sampled(sample_type: wgpu::TextureSampleType, multisampled: bool) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type,
        multisampled,
        view_dimension: wgpu::TextureViewDimension::D2,
    }
}

fn storage_texture(format: wgpu::TextureFormat) -> wgpu::BindingType {
    wgpu::BindingType::StorageTexture {
        access: wgpu::StorageTextureAccess::WriteOnly,
        format,
        view_dimension: wgpu::TextureViewDimension::D2,
    }
}

fn storage(read_only: bool) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only },
        has_dynamic_offset: false,
        min_binding_size: None,
    }
}


const SURF_COUNT: u32 = 4096;
// 32 x 32 x 12 one-meter buckets, 16 particle indices per bucket.
const SURF_SCRATCH_WORDS: u64 = 32 * 32 * 12 * 17 + 64 * 64 + SURF_COUNT as u64;
const SURF_GRID_WORDS: u64 = SURF_SCRATCH_WORDS + 2 * 64 * 64; // persistent foam ping-pong
const SURF_RECORD_BYTES: u64 = 32;

struct SurfSimulation {
    particles: wgpu::Buffer,
    buckets: wgpu::Buffer,
    full_size: bool,
    anchor: Option<DVec3>,
    last_time: Option<f64>,
    parity: u32,
    tick: u32,
}

impl SurfSimulation {
    fn new(device: &wgpu::Device, full_size: bool) -> Self {
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        Self {
            particles: buffer(device, "Igor surf particle ping pong",
                if full_size { u64::from(SURF_COUNT) * 2 * SURF_RECORD_BYTES } else { SURF_RECORD_BYTES }, usage),
            buckets: buffer(device, "Igor surf neighbor buckets",
                if full_size { SURF_GRID_WORDS * 4 } else { 4 }, usage),
            full_size,
            anchor: None,
            last_time: None,
            parity: 0,
            tick: 0,
        }
    }

    fn prepare(&mut self, view: &OceanView, params: &mut Params, encoder: &mut wgpu::CommandEncoder) -> bool {
        let eye = DVec3::from_array(view.eye);
        let height = eye.length() - view.radius;
        if !self.full_size || view.shelf.is_none() || height.abs() > 25.0 || view.storm < 0.18 {
            self.anchor = None;
            self.last_time = None;
            return false;
        }
        let center = eye.normalize() * view.radius;
        let reset = self.anchor.is_none_or(|old| old.distance_squared(center) > 64.0)
            || self.last_time.is_none_or(|old| view.time < old || view.time - old > 0.25);
        if reset {
            self.anchor = Some(center);
            self.parity = 0;
            self.tick = 0;
            encoder.clear_buffer(&self.particles, 0, None);
            encoder.clear_buffer(&self.buckets, 0, None);
        }
        let anchor = self.anchor.expect("active surf domain has an anchor");
        let up = anchor.normalize();
        let east = up.any_orthonormal_vector();
        let north = up.cross(east);
        let dt = self.last_time.map_or(1.0 / 60.0, |old| (view.time - old).clamp(0.0, 1.0 / 30.0)) as f32;
        self.last_time = Some(view.time);
        params.physics_origin = direction_and_w((anchor - eye).as_vec3().to_array(), 1.0);
        params.physics_east = direction_and_w(east.as_vec3().to_array(), dt);
        params.physics_north = direction_and_w(north.as_vec3().to_array(), self.parity as f32);
        params.physics_up = direction_and_w(up.as_vec3().to_array(), (self.tick % 65536) as f32);
        self.parity ^= 1;
        self.tick = self.tick.wrapping_add(1);
        encoder.clear_buffer(&self.buckets, 0, Some(SURF_SCRATCH_WORDS * 4));
        true
    }
}

struct Compute {
    layout: wgpu::BindGroupLayout,
    samples: wgpu::ComputePipeline,
    ocean_occlusion: wgpu::ComputePipeline,
    spray: wgpu::ComputePipeline,
    breaker: wgpu::ComputePipeline,
    surf_bin: wgpu::ComputePipeline,
    surf_density: wgpu::ComputePipeline,
    surf_step: wgpu::ComputePipeline,
    surf_project: wgpu::ComputePipeline,
    foam_deposit: wgpu::ComputePipeline,
    surf_blend: wgpu::ComputePipeline,
    foam_advect: wgpu::ComputePipeline,
    surface: wgpu::ComputePipeline,
}

fn ocean_sample_bytes(size: [u32; 2], planes: u64) -> u64 {
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    let reduced = u64::from(size[0].div_ceil(4)) * u64::from(size[1].div_ceil(4));
    // Mode 4 keeps the full-resolution lip plane separate from the four
    // quarter-resolution surf accumulators, including odd viewport sizes.
    let words = match planes {
        4 => 3 * pixels + 4 * reduced + u64::from(size[0].div_ceil(32)) * u64::from(size[1].div_ceil(32)),
        3 => (3 * pixels).max(2 * pixels + 4 * reduced),
        _ => 2 * pixels,
    };
    words * 4
}

struct Targets {
    size: [u32; 2],
    planes: u64,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    tiles: wgpu::Buffer,
    indirect: wgpu::Buffer,
    samples: wgpu::Buffer,
    draw: wgpu::BindGroup,
}

/// Resolves spatial water samples into at most one point per visible viewport pixel.
pub struct OceanRenderer {
    atlas: wgpu::TextureView,
    shelf: wgpu::TextureView,
    params: wgpu::Buffer,
    compute: HashMap<bool, Compute>,
    draw_layout: wgpu::BindGroupLayout,
    draw_shader: wgpu::ShaderModule,
    draws: HashMap<PipelineKey, wgpu::RenderPipeline>,
    orbital: bool,
    orbit_layout: wgpu::BindGroupLayout,
    orbit_shader: wgpu::ShaderModule,
    orbit_draws: HashMap<PipelineKey, wgpu::RenderPipeline>,
    orbit_bindings: Option<wgpu::BindGroup>,
    targets: Option<Targets>,
    surf: Option<SurfSimulation>,
    local_surf_possible: bool,
    min_water_distance: f32,
}

impl OceanRenderer {
    /// Start a view renderer and upload the host's read-only planet atlas.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, atlas: Bathymetry<'_>) -> Self {
        let vertex = wgpu::ShaderStages::VERTEX;
        let color = sampled(wgpu::TextureSampleType::Float { filterable: false }, false);
        Self {
            atlas: bathymetry(device, queue, atlas),
            shelf: bathymetry(
                device,
                queue,
                Bathymetry {
                    size: [1, 1],
                    texels: &[[0.0; 2]],
                },
            ),
            params: buffer(
                device,
                "Igor ocean view",
                size_of::<Params>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            compute: HashMap::new(),
            draw_layout: device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Igor ocean point list"),
                entries: &[
                    bind(0, vertex, color),
                    bind(1, vertex, color),
                    bind(2, vertex, storage(true)),
                ],
            }),
            draw_shader: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Igor ocean point presentation"),
                source: wgpu::ShaderSource::Wgsl(DRAW.into()),
            }),
            draws: HashMap::new(),
            orbital: false,
            orbit_layout: device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Colibri orbital ocean"),
                entries: &[
                    bind(0, wgpu::ShaderStages::FRAGMENT, wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    }),
                    bind(1, wgpu::ShaderStages::FRAGMENT, color),
                ],
            }),
            orbit_shader: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Colibri orbital sea surface"),
                source: wgpu::ShaderSource::Wgsl(ORBIT_DRAW.into()),
            }),
            orbit_draws: HashMap::new(),
            orbit_bindings: None,
            targets: None,
            surf: None,
            local_surf_possible: true,
            min_water_distance: 0.0,
        }
    }

    /// A conservative host-side dry-domain test. Does not affect ocean geometry.
    pub fn set_local_surf_possible(&mut self, possible: bool) {
        self.local_surf_possible = possible;
    }

    /// Conservative lower bound from the host's fine bathymetry.
    pub fn set_min_water_distance(&mut self, distance: f32) {
        self.min_water_distance = distance.max(0.0);
    }

    /// Replace the local, two-resolution coastal bathymetry grids.
    pub fn set_shelf(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, shelf: Bathymetry<'_>) {
        self.shelf = bathymetry(device, queue, shelf);
    }

    fn compute(device: &wgpu::Device, multisampled: bool) -> Compute {
        let compute = wgpu::ShaderStages::COMPUTE;
        let color = sampled(wgpu::TextureSampleType::Float { filterable: false }, false);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Igor ocean inputs and point outputs"),
            entries: &[
                bind(
                    0,
                    compute,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<Params>() as u64),
                    },
                ),
                bind(1, compute, color),
                bind(2, compute, color),
                bind(3, compute, color),
                bind(
                    4,
                    compute,
                    sampled(wgpu::TextureSampleType::Depth, multisampled),
                ),
                bind(
                    5,
                    compute,
                    storage_texture(wgpu::TextureFormat::Rgba16Float),
                ),
                bind(6, compute, storage_texture(wgpu::TextureFormat::R32Float)),
                bind(7, compute, storage(false)),
                bind(8, compute, storage(false)),
                bind(9, compute, storage(false)),
                bind(10, compute, storage(false)),
                bind(11, compute, storage(false)),
            ],
        });
        let shader = if multisampled {
            SURFACE.replace("texture_depth_2d", "texture_depth_multisampled_2d").replace(
                "return textureLoad(scene_depth, pixel, 0);",
                "var depth = 0.0;\n for (var i = 0u; i < textureNumSamples(scene_depth); i++) {\n  depth = max(depth, textureLoad(scene_depth, pixel, i32(i)));\n }\n return depth;")
        } else {
            SURFACE.to_owned()
        };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Igor ocean point generation"),
            source: wgpu::ShaderSource::Wgsl(shader.into()),
        });
        let pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Igor ocean compute layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |name| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&pipeline),
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let samples = make("generate_surface_points");
        let ocean_occlusion = make("ocean_occlusion_tiles");
        let spray = make("generate_surf_spray");
        let breaker = make("generate_breaker_lip");
        let surf_bin = make("bin_surf_particles");
        let surf_density = make("density_surf_particles");
        let surf_step = make("step_surf_particles");
        let surf_project = make("project_surf_particles");
        let foam_deposit = make("deposit_foam_particles");
        let surf_blend = make("blend_surf_particles");
        let foam_advect = make("advect_foam");
        let surface = make("generate_ocean");
        Compute {
            layout,
            samples,
            ocean_occlusion,
            spray,
            breaker,
            surf_bin,
            surf_density,
            surf_step,
            surf_project,
            foam_deposit,
            surf_blend,
            foam_advect,
            surface,
        }
    }

    fn targets(&self, device: &wgpu::Device, size: [u32; 2], planes: u64) -> Targets {
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING;
        let color = texture(
            device,
            "Igor resolved ocean optics",
            size,
            wgpu::TextureFormat::Rgba16Float,
            usage,
        )
        .create_view(&Default::default());
        let depth = texture(
            device,
            "Igor ocean point depth",
            size,
            wgpu::TextureFormat::R32Float,
            usage,
        )
        .create_view(&Default::default());
        let tiles = buffer(
            device,
            "Igor visible ocean tiles",
            u64::from(size[0].div_ceil(TILE)) * u64::from(size[1].div_ceil(TILE)) * 4,
            wgpu::BufferUsages::STORAGE,
        );
        let samples = buffer(
            device,
            "Igor water coverage and breaker samples",
            ocean_sample_bytes(size, planes),
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        let indirect = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Igor ocean indirect point count"),
            contents: bytemuck::cast_slice(&[0u32, 1, 0, 0]),
            usage: wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST,
        });
        let draw = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Igor compacted ocean points"),
            layout: &self.draw_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: tiles.as_entire_binding(),
                },
            ],
        });
        Targets {
            size,
            planes,
            color,
            depth,
            tiles,
            indirect,
            samples,
            draw,
        }
    }

    /// Encode spatial surface generation and depth-aware resolve against scene textures.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        key: PipelineKey,
        view: OceanView,
        scene: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> Result<(), Box<dyn Error>> {
        self.orbital = DVec3::from_array(view.eye).length() - view.radius >= ORBIT_OCEAN_ALTITUDE;
        if self.orbital {
            // No local geometry, sample buffers, indirect point list or
            // simulation dispatches are required at planetary scale.
            if let Some(surf) = &mut self.surf {
                surf.anchor = None;
                surf.last_time = None;
            }
            let params = Params::new(&view, 0, 4);
            queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
            if self.orbit_bindings.is_none() {
                self.orbit_bindings = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Colibri orbital atlas"),
                    layout: &self.orbit_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.atlas) },
                    ],
                }));
            }
            self.orbit_draws.entry(key).or_insert_with(|| {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Colibri orbital ocean layout"),
                    bind_group_layouts: &[Some(&self.orbit_layout)],
                    immediate_size: 0,
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("Colibri continuous orbital ocean"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &self.orbit_shader,
                        entry_point: Some("vs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.orbit_shader,
                        entry_point: Some("fs"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: key.color, blend: None, write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: key.depth,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: key.samples,
                        ..Default::default()
                    },
                    multiview_mask: None,
                    cache: None,
                })
            });
            return Ok(());
        }
        let size = view.size;
        let coverage_v1 = std::env::var("IGOR_WATER_V1").as_deref() != Ok("0");
        let breaker_v2 = coverage_v1 && std::env::var("IGOR_WATER_V2").as_deref() == Ok("1");
        let real_v4 = coverage_v1 && std::env::var("IGOR_WATER_REAL").as_deref() == Ok("1");
        let physics_v3 = real_v4 || (coverage_v1 && std::env::var("IGOR_WATER_PHYSICS").as_deref() == Ok("1"));
        let water_mode = if real_v4 { 4 } else if physics_v3 { 3 } else if breaker_v2 { 2 } else if coverage_v1 { 1 } else { 0 };
        let planes = if real_v4 { 4 } else if breaker_v2 || physics_v3 { 3 } else { 2 };
        let limits = device.limits();
        if ocean_sample_bytes(size, planes)
            > u64::from(limits.max_storage_buffer_binding_size)
        {
            return Err("ocean viewport exceeds the point depth storage binding size".into());
        }
        if self
            .targets
            .as_ref()
            .is_none_or(|target| target.size != size || target.planes != planes)
        {
            self.targets = Some(self.targets(device, size, planes));
        }
        if self.surf.as_ref().is_none_or(|state| state.full_size != physics_v3) {
            self.surf = Some(SurfSimulation::new(device, physics_v3));
        }
        let surf = self.surf.as_mut().unwrap();
        let target = self.targets.as_ref().unwrap();
        let focal = 0.5 * (size[1] as f32 * view.projection[1].abs())
            .max(size[0] as f32 * view.projection[0].abs());
        let angular = (focal * std::f32::consts::TAU * 1.25)
            .ceil().clamp(2048.0, 8192.0) as u32;
        let radial = (focal * 3.0).ceil().clamp(1024.0, 4096.0) as u32;
        let angular = angular.div_ceil(TILE) * TILE;
        let radial = radial.div_ceil(TILE) * TILE;
        // Keep the original algorithm selectable without a separate build.
        // V1 uses the existing spray plane for validated subpixel coverage.
        // The simulation uses a stable local tangent frame, independent of
        // camera orientation and of the graphics sampling density.
        // OceanView is consumed by Params::new, so update with its values first.
        let mut params = Params::new(&view, angular, water_mode);
        if real_v4 && std::env::var("IGOR_WATER_OCCLUSION").as_deref() != Ok("0") {
            params.waves[15].phase[3] = self.min_water_distance;
        }
        let simulate = if real_v4 && !self.local_surf_possible {
            // Do not advance or allocate work for an entirely dry local domain.
            surf.anchor = None;
            surf.last_time = None;
            false
        } else {
            surf.prepare(&view, &mut params, encoder)
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let compute = self
            .compute
            .entry(key.samples > 1)
            .or_insert_with(|| Self::compute(device, key.samples > 1));
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Igor ocean frame"),
            layout: &compute.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.atlas),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.shelf),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&target.color),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&target.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: target.tiles.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: target.indirect.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: target.samples.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: surf.particles.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: surf.buckets.as_entire_binding(),
                },
            ],
        });
        encoder.clear_buffer(&target.indirect, 0, Some(4));
        encoder.clear_buffer(&target.samples, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Igor ocean geometry and optics"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &bindings, &[]);
            if real_v4 && std::env::var("IGOR_WATER_OCCLUSION").as_deref() != Ok("0") {
                pass.set_pipeline(&compute.ocean_occlusion);
                pass.dispatch_workgroups(size[0].div_ceil(32), size[1].div_ceil(32), 1);
            }
            pass.set_pipeline(&compute.samples);
            // Density follows screen resolution, without storing a mesh or a point cloud.
            pass.dispatch_workgroups(angular.div_ceil(64), radial, 1);
            if simulate {
                pass.set_pipeline(&compute.surf_bin);
                pass.dispatch_workgroups(SURF_COUNT.div_ceil(64), 1, 1);
                if real_v4 {
                    pass.set_pipeline(&compute.surf_density);
                    pass.dispatch_workgroups(SURF_COUNT.div_ceil(64), 1, 1);
                }
                pass.set_pipeline(&compute.surf_step);
                pass.dispatch_workgroups(SURF_COUNT.div_ceil(64), 1, 1);
                if real_v4 {
                    // Mode 4 only deposits landed foam. No sphere rasterization
                    // is performed, so use one invocation instead of a whole
                    // workgroup per particle.
                    pass.set_pipeline(&compute.foam_deposit);
                    pass.dispatch_workgroups(SURF_COUNT.div_ceil(64), 1, 1);
                    pass.set_pipeline(&compute.foam_advect);
                    pass.dispatch_workgroups(8, 8, 1);
                } else {
                    pass.set_pipeline(&compute.surf_project);
                    pass.dispatch_workgroups(SURF_COUNT, 1, 1);
                    pass.set_pipeline(&compute.surf_blend);
                    pass.dispatch_workgroups(SURF_COUNT, 1, 1);
                }
            } else if breaker_v2 && !physics_v3 {
                pass.set_pipeline(&compute.breaker);
                pass.dispatch_workgroups(1024, 8, 1);
            } else if !coverage_v1 {
                pass.set_pipeline(&compute.spray);
                pass.dispatch_workgroups(64, 1, 48);
            }
            // Keep the continuous overturning sheet even outside the local
            // particle domain; mode 4 has an independent screen depth plane.
            if real_v4 {
                pass.set_pipeline(&compute.breaker);
                pass.dispatch_workgroups(1024, 8, 1);
            }
            pass.set_pipeline(&compute.surface);
            pass.dispatch_workgroups(size[0].div_ceil(TILE), size[1].div_ceil(TILE), 1);
        }
        self.draws.entry(key).or_insert_with(|| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Igor ocean draw layout"),
                bind_group_layouts: &[Some(&self.draw_layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Igor point ocean"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &self.draw_shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.draw_shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: key.color,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::PointList,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: key.depth,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: key.samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        });
        Ok(())
    }

    /// Draw the compacted point list into the pre-existing scene attachments.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, key: PipelineKey) {
        if self.orbital {
            if let Some(bindings) = &self.orbit_bindings {
                pass.set_pipeline(&self.orbit_draws[&key]);
                pass.set_bind_group(0, bindings, &[]);
                pass.draw(0..3, 0..1);
            }
            return;
        }
        let Some(target) = &self.targets else { return };
        pass.set_pipeline(&self.draws[&key]);
        pass.set_bind_group(0, &target.draw, &[]);
        pass.draw_indirect(&target.indirect, 0);
    }
}
