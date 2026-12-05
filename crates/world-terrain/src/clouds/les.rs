//! Texture and planet-fixed placement of the isolated LES reference.

use std::{fs, path::Path};

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    math::{DMat3, DVec3},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use world_core::{coordinates::terrain_aligned_direction, planet::RADIUS};

const HEADER_BYTES: usize = 48;
const MAX_AXIS: u32 = 256;
const DEFAULT_VOLUME: &str = "target/colibri-les/cloud.les";

#[derive(Clone, Copy)]
pub(super) struct Placement {
    origin: DVec3,
    local_from_planet: DMat3,
    pub size: Vec3,
}

impl Placement {
    fn palm_coast(size: Vec3, altitude: f64) -> Self {
        // Palm Coast spawn and heading in authored terrain coordinates.
        let spawn = terrain_aligned_direction(DVec3::new(
            -0.97684968336687,
            0.21339114535822,
            0.01512994344821,
        ));
        let target = terrain_aligned_direction(DVec3::new(
            -0.97687041136832,
            0.21331238468388,
            0.01490053467382,
        ));
        let forward = (target - spawn * target.dot(spawn)).normalize();
        let up = (spawn + forward * (1_400.0 / RADIUS)).normalize();
        let forward = (forward - up * forward.dot(up)).normalize();
        let right = forward.cross(up);
        let origin = up * (RADIUS + altitude)
            - 0.5 * (right * f64::from(size.x) + forward * f64::from(size.y));
        Self {
            origin,
            local_from_planet: DMat3::from_cols(right, forward, up).transpose(),
            size,
        }
    }

    pub fn from_camera(self, eye: DVec3) -> Mat4 {
        let local = self.local_from_planet;
        Mat4::from_cols(
            local.x_axis.as_vec3().extend(0.0),
            local.y_axis.as_vec3().extend(0.0),
            local.z_axis.as_vec3().extend(0.0),
            (local * (eye - self.origin)).as_vec3().extend(1.0),
        )
    }
}

pub(super) fn load() -> (Image, Placement) {
    let path = std::env::var_os("IGOR_CLOUD_LES_PATH").unwrap_or_else(|| DEFAULT_VOLUME.into());
    let path = Path::new(&path);
    let load = || {
        let length = fs::metadata(path).map_err(|error| error.to_string())?.len();
        if length > (HEADER_BYTES + 2 * (MAX_AXIS as usize).pow(3)) as u64 {
            return Err("volume exceeds the experimental texture limit".to_owned());
        }
        let bytes = fs::read(path).map_err(|error| error.to_string())?;
        decode(bytes).map_err(str::to_owned)
    };
    let (image, placement) = load().unwrap_or_else(|error| {
        panic!(
            "Could not load LES cloud {}: {error}. Run tools/prepare_colibri_les.py first.",
            path.display()
        )
    });
    let dim = image.texture_descriptor.size;
    info!(
        "LES cloud: {} ({}×{}×{} R16Float, {} texture bytes, {} m)",
        path.display(),
        dim.width,
        dim.height,
        dim.depth_or_array_layers,
        image.data.as_ref().map_or(0, Vec::len),
        placement.size
    );
    (image, placement)
}

fn decode(mut bytes: Vec<u8>) -> Result<(Image, Placement), &'static str> {
    if bytes.len() < HEADER_BYTES || &bytes[..8] != b"COLLES01" {
        return Err("expected COLLES01 header");
    }
    let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let dims = [word(8), word(12), word(16)];
    if dims.iter().any(|&axis| !(2..=MAX_AXIS).contains(&axis)) {
        return Err("invalid texture dimensions");
    }
    let float = |offset| f32::from_bits(word(offset));
    let size = Vec3::new(float(20), float(24), float(28));
    let altitude = float(32);
    if !size.is_finite()
        || size.min_element() <= 0.0
        || !altitude.is_finite()
        || bytes.len() != HEADER_BYTES + 2 * dims.iter().product::<u32>() as usize
    {
        return Err("invalid physical bounds or payload length");
    }
    let texels = bytes.split_off(HEADER_BYTES);
    if texels.chunks_exact(2).any(|texel| {
        let bits = u16::from_le_bytes([texel[0], texel[1]]);
        bits >= 0x7c00
    }) {
        return Err("expected finite nonnegative R16Float extinction");
    }
    let mut image = Image::new(
        Extent3d {
            width: dims[0],
            height: dims[1],
            depth_or_array_layers: dims[2],
        },
        TextureDimension::D3,
        texels,
        TextureFormat::R16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::linear();
    Ok((image, Placement::palm_coast(size, f64::from(altitude))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_layout_and_camera_coordinates() {
        let mut bytes = b"COLLES01".to_vec();
        for dim in [2_u32; 3] {
            bytes.extend(dim.to_le_bytes());
        }
        for value in [50.0_f32, 50.0, 60.0, 700.0, 12.5, 12.5, 15.0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([0; 16]);
        let (image, placement) = decode(bytes.clone()).unwrap();
        assert_eq!(image.texture_descriptor.format, TextureFormat::R16Float);
        assert_eq!(image.data.unwrap().len(), 16);
        let local = DVec3::new(12.5, 37.5, 45.0);
        let eye = placement.origin + placement.local_from_planet.transpose() * local;
        assert!(
            placement
                .from_camera(eye)
                .w_axis
                .truncate()
                .abs_diff_eq(local.as_vec3(), 1e-5)
        );
        bytes.pop();
        assert!(decode(bytes).is_err());
    }
}
