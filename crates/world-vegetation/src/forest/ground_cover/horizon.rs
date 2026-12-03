//! Cached premultiplied ground cover for the terrain material.

use std::{collections::HashMap, fs, path::Path, time::Instant};

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    math::DVec3,
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor,
        TextureViewDimension,
    },
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
};
use world_core::{
    canopy::{CanopyCascade, GroundCoverAtlas, GroundCoverLayout, GROUND_COVER_LAYERS},
    planet::{HEIGHT_SOURCE_PATH, LAKE_MASK_PATH, OCEAN_ATLAS_PATH, RADIUS, RIVER_ATLAS_PATH},
    runtime::{
        GridTransform, ReferenceFrames, WorldAssets, WorldCamera, WorldMovement, WorldReady,
    },
    SurfaceHeights,
};

use super::{ecology, Patch, FADE_END, POINT_FADE_END};
use crate::forest::tangent_basis;

const SIDE: usize = 64;
const GLOBE_SIDE: usize = 128;
const STEPS: [f64; 3] = [12.0, 100.0, 780.0];
const TILES: usize = STEPS.len();
const RESAMPLE_LIMIT: f64 = 0.30;
const BLEND_TIME: f32 = 0.38;

pub(super) fn enabled() -> bool {
    std::env::var("IGOR_GROUND_COVER_HORIZON").as_deref() == Ok("1")
}

pub(super) fn install(app: &mut App) {
    if !enabled() || app.get_sub_app(bevy::render::RenderApp).is_none() {
        return;
    }
    app.add_systems(Startup, setup.after(WorldReady))
        .add_systems(Update, update.after(WorldMovement));
}

#[derive(Clone, Copy, Debug)]
struct Projection {
    up: DVec3,
    east: DVec3,
    north: DVec3,
    step: f64,
}

impl Projection {
    fn new(up: DVec3, step: f64) -> Self {
        let (east, north) = tangent_basis(up);
        Self {
            up,
            east,
            north,
            step,
        }
    }

    fn direction(self, x: usize, y: usize) -> DVec3 {
        let xy = |i| (i as f64 + 0.5 - SIDE as f64 * 0.5) * self.step / RADIUS;
        (self.up + self.east * xy(x) + self.north * xy(y)).normalize()
    }

    fn layer(self, amount: f32) -> CanopyCascade {
        CanopyCascade {
            east: self
                .east
                .as_vec3()
                .extend((self.step * SIDE as f64 * 0.5 / RADIUS) as f32),
            north: self.north.as_vec3().extend(self.step as f32),
            center: self.up.as_vec3().extend(amount),
        }
    }

    fn needs_update(self, up: DVec3) -> bool {
        self.up.distance(up) * RADIUS > self.step * SIDE as f64 * RESAMPLE_LIMIT
    }
}

struct Tile {
    projection: Projection,
    mips: Vec<u8>,
    cpu_ms: f64,
    summaries: HashMap<Patch, Vec4>,
}

#[derive(Default)]
struct Stream {
    tiles: [Option<Projection>; TILES],
    latest: [usize; TILES],
    blend: [f32; TILES],
    jobs: [Option<Task<Tile>>; TILES],
    globe: Option<Task<Vec<u8>>>,
    revision: u64,
    next_check: f64,
    last_report: f64,
    summaries: HashMap<Patch, Vec4>,
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    assets: Res<WorldAssets>,
    heights: Res<SurfaceHeights>,
) {
    let path = assets.directory().to_owned();
    let heights = heights.clone();
    let globe = AsyncComputeTaskPool::get().spawn(async move { globe_data(&path, &heights) });
    let far = if crate::forest::plant_points::enabled() {
        POINT_FADE_END
    } else {
        FADE_END
    };
    commands.insert_resource(GroundCoverAtlas {
        regional: images.add(atlas(
            SIDE,
            TextureViewDimension::D2Array,
            GROUND_COVER_LAYERS,
        )),
        globe: images.add(atlas(GLOBE_SIDE, TextureViewDimension::Cube, 6)),
        layout: GroundCoverLayout {
            fade: Vec4::new(far * 0.56, far, 0.0, f32::from(super::distant::enabled())),
            ..default()
        },
    });
    commands.insert_resource(AtlasWorker(Stream {
        globe: Some(globe),
        ..default()
    }));
}

#[derive(Resource)]
struct AtlasWorker(Stream);

fn update(
    cameras: Query<(Entity, GridTransform), With<WorldCamera>>,
    frames: ReferenceFrames,
    time: Res<Time>,
    heights: Res<SurfaceHeights>,
    mut cover: ResMut<GroundCoverAtlas>,
    mut images: ResMut<Assets<Image>>,
    mut worker: ResMut<AtlasWorker>,
) {
    let tracker = &mut worker.0;
    let Ok((entity, grid)) = cameras.single() else {
        return;
    };
    let Some(frame) = frames.parent_frame(entity) else {
        return;
    };
    let eye = frame.grid_position_double(&grid.cell, &grid.transform);
    let Some(up) = eye.try_normalize() else {
        return;
    };
    if tracker.revision != heights.construction_revision() {
        tracker.revision = heights.construction_revision();
        tracker.jobs = default();
        tracker.tiles = default();
        tracker.summaries.clear();
        tracker.next_check = 0.0;
    }
    let dt = time.delta_secs().min(0.06);
    let now = time.elapsed_secs_f64();
    let profiling = std::env::var("IGOR_GROUND_COVER_STATS").as_deref() == Ok("1");
    let start = profiling.then(Instant::now);
    if let Some(data) = tracker
        .globe
        .as_mut()
        .and_then(|task| block_on(poll_once(task)))
    {
        images.get_mut(&cover.globe).unwrap().data = Some(data);
        tracker.globe = None;
    }
    if tracker.globe.is_none() && cover.layout.fade.z < 1.0 {
        cover.layout.fade.z = (cover.layout.fade.z + dt / BLEND_TIME).min(1.0);
    }

    for (level, step) in STEPS.into_iter().enumerate() {
        let latest = tracker.latest[level];
        let first = level * 2;
        if tracker.blend[level] < 1.0 && tracker.tiles[level].is_some() {
            tracker.blend[level] = (tracker.blend[level] + dt / BLEND_TIME).min(1.0);
            let weight = tracker.blend[level];
            cover.layout.layers[first + latest].center.w = weight;
            let previous = &mut cover.layout.layers[first + (1 - latest)].center;
            if previous.truncate().length_squared() > 0.5 {
                previous.w = 1.0 - weight;
            }
        }
        let altitude = eye.length() - RADIUS;
        if let Some(tile) = tracker.jobs[level]
            .as_mut()
            .and_then(|task| block_on(poll_once(task)))
        {
            tracker.jobs[level] = None;
            if level == 0 {
                tracker.summaries = tile.summaries;
            }
            if tile.projection.up.distance(up) * RADIUS < step * SIDE as f64 * 0.54 {
                let latest = 1 - latest;
                let slot = first + latest;
                let mut image = images.get_mut(&cover.regional).unwrap();
                let stride = tile.mips.len();
                image.data.as_mut().unwrap()[slot * stride..(slot + 1) * stride]
                    .copy_from_slice(&tile.mips);
                cover.layout.layers[slot] = tile.projection.layer(0.0);
                tracker.latest[level] = latest;
                tracker.tiles[level] = Some(tile.projection);
                tracker.blend[level] = 0.0;
                if profiling {
                    info!(
                        "Ground cover regional tile {level}: {:.2} ms worker CPU",
                        tile.cpu_ms
                    );
                }
            }
        }
        let need = altitude < step * SIDE as f64 * 4.0
            && tracker.tiles[level]
                .is_none_or(|tile| tracker.blend[level] >= 1.0 && tile.needs_update(up));
        if need && now >= tracker.next_check && tracker.jobs[level].is_none() {
            let heights = heights.clone();
            let projection = Projection::new(up, step);
            let previous = if level == 0 {
                std::mem::take(&mut tracker.summaries)
            } else {
                HashMap::new()
            };
            tracker.jobs[level] =
                Some(AsyncComputeTaskPool::get().spawn(async move {
                    regional_tile(&heights, projection, level == 0, previous)
                }));
        }
    }
    if now >= tracker.next_check {
        tracker.next_check = now + 0.32;
    }
    if let Some(start) = start.filter(|_| now > tracker.last_report + 1.0) {
        tracker.last_report = now;
        info!(
            "Ground cover atlas: {:.3} ms update CPU",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
}

fn encode(color: Vec4) -> [u8; 4] {
    color
        .to_array()
        .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn regional_tile(
    heights: &SurfaceHeights,
    projection: Projection,
    exact: bool,
    mut previous: HashMap<Patch, Vec4>,
) -> Tile {
    let start = Instant::now();
    let mut patches = HashMap::new();
    let mut pixels = Vec::with_capacity(SIDE * SIDE);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let up = projection.direction(x, y);
            let value = if exact {
                let key = Patch::at(up);
                *patches.entry(key).or_insert_with(|| {
                    previous
                        .remove(&key)
                        .unwrap_or_else(|| ecology::patch_summary(heights, key))
                })
            } else {
                ecology::expected(heights, up, projection.step)
            };
            pixels.push(encode(value));
        }
    }
    Tile {
        projection,
        mips: mips(SIDE, pixels),
        cpu_ms: start.elapsed().as_secs_f64() * 1000.0,
        summaries: patches,
    }
}

fn globe_data(root: &Path, heights: &SurfaceHeights) -> Vec<u8> {
    let path = cache_path(root);
    let bytes = mip_size(GLOBE_SIDE) * 6;
    if let Ok(data) = fs::read(&path) {
        if data.len() == bytes {
            return data;
        }
    }
    let start = Instant::now();
    let mut result = Vec::with_capacity(bytes);
    for face in 0..6 {
        let mut pixels = Vec::with_capacity(GLOBE_SIDE * GLOBE_SIDE);
        for y in 0..GLOBE_SIDE {
            for x in 0..GLOBE_SIDE {
                let uv = |p| (p as f64 + 0.5) * 2.0 / GLOBE_SIDE as f64 - 1.0;
                let up = crate::forest::canopy::cube_ray(face, uv(x), uv(y));
                pixels.push(encode(ecology::expected(
                    heights,
                    up,
                    2.0 * RADIUS / GLOBE_SIDE as f64,
                )));
            }
        }
        result.extend(mips(GLOBE_SIDE, pixels));
    }
    if let Some(directory) = path.parent() {
        if fs::create_dir_all(directory).is_ok() {
            let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
            if fs::write(&temporary, &result).is_ok() {
                let _ = fs::rename(temporary, path);
            }
        }
    }
    info!(
        "Planet ground-cover atlas baked in {:.2} s",
        start.elapsed().as_secs_f64()
    );
    result
}

fn cache_path(root: &Path) -> std::path::PathBuf {
    let mut hash = blake3::Hasher::new();
    hash.update(b"colibri-ground-cover-v1");
    for relative in [
        HEIGHT_SOURCE_PATH,
        LAKE_MASK_PATH,
        OCEAN_ATLAS_PATH,
        RIVER_ATLAS_PATH,
    ] {
        let location = root.join(relative);
        let add = |hash: &mut blake3::Hasher, path: &Path| {
            if let Ok(meta) = path.metadata() {
                hash.update(&meta.len().to_le_bytes());
                if let Ok(time) = meta.modified().and_then(|v| {
                    v.duration_since(std::time::UNIX_EPOCH)
                        .map_err(std::io::Error::other)
                }) {
                    hash.update(&time.as_nanos().to_le_bytes());
                }
            }
        };
        add(&mut hash, &location);
        for face in 0..6 {
            for extension in ["png", "tif"] {
                add(&mut hash, &location.join(format!("face{face}.{extension}")));
            }
        }
    }
    let name = format!("ground-cover-{}.rgba", &hash.finalize().to_hex()[..20]);
    root.parent().unwrap_or(root).join(".igor-cache").join(name)
}

fn mip_size(mut side: usize) -> usize {
    let mut size = 0;
    while side != 0 {
        size += side * side * 4;
        side /= 2;
    }
    size
}

fn mips(mut side: usize, mut pixels: Vec<[u8; 4]>) -> Vec<u8> {
    let mut data = Vec::with_capacity(mip_size(side));
    loop {
        data.extend(pixels.iter().flatten());
        if side == 1 {
            break;
        }
        let mut next = Vec::with_capacity(side * side / 4);
        for y in (0..side).step_by(2) {
            for x in (0..side).step_by(2) {
                let first = y * side + x;
                next.push(std::array::from_fn(|channel| {
                    let sum: u16 = [first, first + 1, first + side, first + side + 1]
                        .into_iter()
                        .map(|i| u16::from(pixels[i][channel]))
                        .sum();
                    ((sum + 2) / 4) as u8
                }));
            }
        }
        side /= 2;
        pixels = next;
    }
    data
}

fn atlas(side: usize, dimension: TextureViewDimension, layers: usize) -> Image {
    let mut image = Image::new_uninit(
        Extent3d {
            width: side as u32,
            height: side as u32,
            depth_or_array_layers: layers as u32,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::default(),
    );
    image.data = Some(vec![0; mip_size(side) * layers]);
    image.data_order = TextureDataOrder::LayerMajor;
    image.texture_descriptor.mip_level_count = side.ilog2() + 1;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(dimension),
        ..default()
    });
    image.sampler = ImageSampler::linear();
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_mip_preserves_premultiplied_color() {
        let data = mips(2, vec![[128, 64, 32, 255], [0; 4], [0; 4], [0; 4]]);
        assert_eq!(&data[16..], &[32, 16, 8, 64]);
        assert_eq!(data.len(), mip_size(2));
    }

    #[test]
    fn tile_projects_consistently_in_planet_coordinates() {
        let up = DVec3::new(0.72, 0.09, -0.75).normalize();
        let tile = Projection::new(up, STEPS[0]);
        let direction = tile.direction(17, 29);
        let scale = direction.dot(up) * tile.step / RADIUS;
        let x = direction.dot(tile.east) / scale + SIDE as f64 * 0.5 - 0.5;
        let y = direction.dot(tile.north) / scale + SIDE as f64 * 0.5 - 0.5;
        assert!((x - 17.0).abs() < 1e-8 && (y - 29.0).abs() < 1e-8);
    }
}
