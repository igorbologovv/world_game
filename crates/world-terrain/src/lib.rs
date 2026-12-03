#![warn(missing_docs)]
//! Adaptive spherical terrain rendering and its lighting and atmosphere.

mod celestial;
mod clouds;
mod surface_materials;
mod surface_water;
mod terrain_surface;
mod point_surface;

use bevy::{
    image::{
        ImageAddressMode, ImageFilterMode, ImageLoaderSettings, ImageSampler,
        ImageSamplerDescriptor,
    },
    light::{atmosphere::ScatteringMedium, Atmosphere},
    pbr::MaterialPlugin,
    prelude::*,
    reflect::TypePath,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};
use surface_materials::SurfaceTextures;
use world_core::{
    canopy::{CanopyLayout, ForestCanopy},
    planet::RADIUS,
    runtime::{PlanetRoot, WorldMovement, WorldReady},
};

/// Register terrain materials, chunk streaming, lighting, atmosphere, and clouds.
///
/// Install with the shared world space plugin. Streaming reads a camera marked
/// with [`WorldCamera`](world_core::runtime::WorldCamera).
pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        celestial::install(app);
        clouds::install(app);
        point_surface::install(app);
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default())
            .insert_resource(ClearColor(Color::BLACK))
            .add_systems(Startup, setup.after(WorldReady))
            .add_systems(
                Update,
                surface_materials::load.run_if(resource_exists::<SurfaceTextures>),
            )
            .add_systems(Update, toggle_canopy_debug)
            .add_systems(Update, update_canopy)
            .add_systems(Update, sync_point_exposure)
            .add_systems(Update, terrain_surface::stream.after(WorldMovement));
    }
}

#[derive(Asset, AsBindGroup, TypePath, Clone)]
struct TerrainMaterial {
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    albedo: Handle<Image>,
    #[texture(2, dimension = "2d_array")]
    normal_roughness: Handle<Image>,
    #[texture(3, dimension = "2d_array")]
    detail_albedo: Handle<Image>,
    #[texture(4, dimension = "2d_array")]
    detail_normal_roughness: Handle<Image>,
    #[uniform(5)]
    detail_enabled: u32,
    // F9 cycles normal terrain, forest density and canopy color.
    #[uniform(6)]
    terrain_debug_mode: u32,
    #[uniform(7)]
    planet_radius: f32,
    #[texture(8, dimension = "2d_array")]
    #[sampler(9)]
    canopy_atlas: Option<Handle<Image>>,
    #[uniform(10)]
    canopy_layout: CanopyLayout,
    #[texture(11)]
    #[sampler(12)]
    crown_detail: Option<Handle<Image>>,
    #[texture(13, dimension = "cube")]
    #[sampler(14)]
    globe_canopy: Option<Handle<Image>>,
    #[texture(15, dimension = "2d_array")]
    biome_albedo_height: Handle<Image>,
    #[texture(16, dimension = "2d_array")]
    biome_normal_roughness: Handle<Image>,
    #[uniform(17)]
    biome_enabled: u32,
    #[uniform(18)]
    point_transition: Vec4,
    #[texture(19)]
    #[sampler(20)]
    distant_crowns: Option<Handle<Image>>,
}

impl TerrainMaterial {
    fn load(asset_server: &AssetServer) -> Self {
        // Base layers use the order sand, grass, dirt, rock, snow.
        let albedo = asset_server
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                    address_mode_u: ImageAddressMode::Repeat,
                    address_mode_v: ImageAddressMode::Repeat,
                    mag_filter: ImageFilterMode::Linear,
                    min_filter: ImageFilterMode::Linear,
                    mipmap_filter: ImageFilterMode::Linear,
                    ..default()
                });
            })
            .load("textures/terrain/albedo.ktx2");
        let normal_roughness = asset_server
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| settings.is_srgb = false)
            .load("textures/terrain/normal-roughness.ktx2");
        Self {
            // Valid array bindings let the base terrain render during detail loading.
            detail_albedo: albedo.clone(),
            detail_normal_roughness: normal_roughness.clone(),
            biome_albedo_height: albedo.clone(),
            biome_normal_roughness: normal_roughness.clone(),
            biome_enabled: 0,
            point_transition: Vec4::new(point_surface::range(), 1.0, u32::from(point_surface::enabled()) as f32, 0.0),
            albedo,
            normal_roughness,
            detail_enabled: 0,
            terrain_debug_mode: 0,
            planet_radius: RADIUS as f32,
            canopy_atlas: None,
            canopy_layout: CanopyLayout::default(),
            crown_detail: None,
            globe_canopy: None,
            distant_crowns: None,
        }
    }
}

fn sync_point_exposure(
    terrain: Option<Res<terrain_surface::TerrainSurface>>,
    cameras: Query<&bevy::camera::Exposure, With<world_core::runtime::WorldCamera>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    if !point_surface::enabled() { return; }
    let Some(terrain) = terrain else { return; };
    let Ok(exposure) = cameras.single() else { return; };
    let scale = exposure.exposure() / (bevy::camera::Exposure { ev100: 13.0 }).exposure();
    if materials.get(&terrain.material).is_some_and(|m| m.point_transition.y != scale) {
        if let Some(mut material) = materials.get_mut(&terrain.material) { material.point_transition.y = scale; }
    }
}

fn update_canopy(
    canopy: Option<Res<ForestCanopy>>,
    terrain: Option<Res<terrain_surface::TerrainSurface>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    let (Some(canopy), Some(terrain)) = (canopy, terrain) else {
        return;
    };
    if canopy.is_changed() || terrain.is_added() {
        if let Some(mut material) = materials.get_mut(&terrain.material) {
            material.canopy_atlas = Some(canopy.atlas.clone());
            material.crown_detail = Some(canopy.crowns.clone());
            material.globe_canopy = Some(canopy.globe.clone());
            material.canopy_layout = canopy.layout;
        }
    }
}
/// Cycle diagnostic overlays for global forest coverage and its canopy colors.
fn toggle_canopy_debug(
    keyboard: Option<Res<ButtonInput<KeyCode>>>,
    terrain: Option<Res<terrain_surface::TerrainSurface>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    if !keyboard.is_some_and(|input| input.just_pressed(KeyCode::F9)) {
        return;
    }
    let Some(terrain) = terrain else {
        return;
    };
    if let Some(mut material) = materials.get_mut(&terrain.material) {
        material.terrain_debug_mode = (material.terrain_debug_mode + 1) % 4;
        info!(
            "Planet forest diagnostic: {} (F9 to cycle)",
            match material.terrain_debug_mode {
                1 => "forest coverage (grayscale)",
                2 => "canopy colors",
                3 => "canopy cascade contributions",
                _ => "normal terrain",
            }
        );
    }
}

impl Material for TerrainMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/spherical.wesl".into()
    }
}

// Bake one periodic, reusable crown relief tile at startup. R/G encode
// signed analytic slopes, B encodes diffuse shade. Mips average the
// linear quantities before shading, suppressing distant sparkle.
fn distant_crown_texture() -> Image {
    use bevy::{
        asset::RenderAssetUsages,
        render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    };
    const SIDE: usize = 512;
    const CELLS: i32 = 32;
    fn hash(x: i32, y: i32, salt: u32) -> f32 {
        let mut h = (x.rem_euclid(CELLS) as u32)
            .wrapping_mul(0x9e3779b9)
            ^ (y.rem_euclid(CELLS) as u32).wrapping_mul(0x85ebca6b)
            ^ salt;
        h ^= h >> 16;
        h = h.wrapping_mul(0x7feb352d);
        h ^= h >> 15;
        h = h.wrapping_mul(0x846ca68b);
        h ^= h >> 16;
        (h >> 8) as f32 / 16_777_216.0
    }
    fn quantize(v: f32) -> u8 {
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    }
    let mut pixels = Vec::<[u8; 4]>::with_capacity(SIDE * SIDE * 4 / 3);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let uv = Vec2::new(x as f32 + 0.5, y as f32 + 0.5)
                * (CELLS as f32 / SIDE as f32);
            let cell = uv.floor().as_ivec2();
            let local = uv - cell.as_vec2();
            let mut top = 0.0f32;
            let mut grad = Vec2::ZERO;
            let mut tone = 0.0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let ix = cell.x + dx;
                    let iy = cell.y + dy;
                    let hx = hash(ix, iy, 17);
                    let hy = hash(ix, iy, 71);
                    let hz = hash(ix, iy, 137);
                    let d = local - Vec2::new(dx as f32, dy as f32)
                        - (Vec2::new(hx, hy) - Vec2::splat(0.5)) * 0.34;
                    let radius = 0.58 + 0.19 * hz;
                    let height = 0.72 + 0.40 * hx;
                    let peak = height * (1.0 - d.length_squared() / (radius * radius)).max(0.0);
                    if peak > top {
                        top = peak;
                        grad = d * (-0.52 * height / (radius * radius));
                        tone = hy - 0.5;
                    }
                }
            }
            let t = ((top - 0.02) / 0.82).clamp(0.0, 1.0);
            let shade = 0.46 + 0.86 * t * t * (3.0 - 2.0 * t)
                + tone * 0.18 * (top * 3.0).min(1.0);
            pixels.push([quantize(0.5 + grad.x * 0.5),
                quantize(0.5 + grad.y * 0.5), quantize(shade * 0.5), 255]);
        }
    }
    let mut side = SIDE;
    let mut offset = 0;
    while side > 1 {
        for y in (0..side).step_by(2) {
            for x in (0..side).step_by(2) {
                let i = offset + y * side + x;
                let taps = [pixels[i], pixels[i+1], pixels[i+side], pixels[i+side+1]];
                pixels.push(std::array::from_fn(|c| {
                    ((taps.iter().map(|p| u16::from(p[c])).sum::<u16>() + 2) / 4) as u8
                }));
            }
        }
        offset += side * side;
        side /= 2;
    }
    let mut image = Image::new_uninit(
        Extent3d { width: SIDE as u32, height: SIDE as u32, depth_or_array_layers: 1 },
        TextureDimension::D2, TextureFormat::Rgba8Unorm, RenderAssetUsages::default(),
    );
    image.texture_descriptor.mip_level_count = SIDE.ilog2() + 1;
    image.data = Some(pixels.into_iter().flatten().collect());
    let mut sampler = ImageSamplerDescriptor::linear();
    sampler.address_mode_u = ImageAddressMode::Repeat;
    sampler.address_mode_v = ImageAddressMode::Repeat;
    image.sampler = ImageSampler::Descriptor(sampler);
    image
}

fn setup(
    mut commands: Commands,
    root: Res<PlanetRoot>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
    mut mediums: ResMut<Assets<ScatteringMedium>>,
    mut images: ResMut<Assets<Image>>,
    assets: Res<AssetServer>,
) {
    let mut terrain_material = TerrainMaterial::load(&assets);
    terrain_material.distant_crowns = Some(images.add(distant_crown_texture()));
    let material = materials.add(terrain_material);
    let biome_materials = std::env::var_os("WORLD_TERRAIN_LEGACY_DETAIL").is_none();
    commands.insert_resource(SurfaceTextures::request(
        material.clone(),
        &assets,
        biome_materials,
    ));
    commands.insert_resource(terrain_surface::TerrainSurface::new(
        material,
        biome_materials,
    ));

    // One physically based atmosphere centered on the actual spherical planet,
    // not on a ground-level flat plane. RADIUS is in meters, as required by
    // Bevy's scattering equations. The planet root is transformed by big_space
    // relative to the floating origin, so the atmosphere follows that origin.
    // Keep the Earth medium's 60 km density profile to preserve scale heights.
    let scattering = mediums.add(ScatteringMedium::earth(256, 256));
    commands.entity(root.entity()).insert(Atmosphere {
        inner_radius: RADIUS as f32,
        outer_radius: RADIUS as f32 + 60_000.0,
        ground_albedo: Vec3::splat(0.27),
        medium: scattering,
    });

    // The atmosphere's generated environment lighting supplies the blue sky
    // fill. A large uniform ambient term would wash out shadow contrast.
    commands.insert_resource(GlobalAmbientLight::NONE);
}
