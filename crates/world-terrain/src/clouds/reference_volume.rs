//! Density textures and planet-fixed placement for isolated reference clouds.

use std::{
    fs,
    io::{self, Read},
    path::PathBuf,
};

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    math::{DMat3, DVec3},
    prelude::*,
    render::{
        render_resource::{Extent3d, TextureDimension, TextureFormat},
        renderer::{RenderAdapterInfo, RenderDevice},
    },
};
use world_core::{coordinates::terrain_aligned_direction, planet::RADIUS};

use super::CloudSource;

const HEADER_BYTES: usize = 48;
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy)]
struct Header {
    dims: [u32; 3],
    size: Vec3,
    altitude: f64,
    bytes: u64,
}

impl Header {
    fn parse(
        bytes: &[u8; HEADER_BYTES],
        source: CloudSource,
        max_axis: u32,
    ) -> Result<Self, String> {
        let magic = if source == CloudSource::Disney {
            b"COLDIS01"
        } else {
            b"COLLES01"
        };
        if &bytes[..8] != magic {
            return Err(format!(
                "expected {} volume header",
                String::from_utf8_lossy(magic)
            ));
        }
        let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let dims = [word(8), word(12), word(16)];
        if dims.iter().any(|&axis| !(2..=max_axis).contains(&axis)) {
            return Err(format!(
                "3D texture dimensions {dims:?} exceed the {max_axis}-texel axis limit"
            ));
        }
        let float = |offset| f32::from_bits(word(offset));
        let size = Vec3::new(float(20), float(24), float(28));
        let altitude = float(32);
        if !size.is_finite() || size.min_element() <= 0.0 || !altitude.is_finite() {
            return Err("invalid physical bounds".to_owned());
        }
        Ok(Self {
            dims,
            size,
            altitude: f64::from(altitude),
            bytes: 2 * dims.into_iter().map(u64::from).product::<u64>(),
        })
    }

    fn image(self, texels: Vec<u8>) -> Result<Image, String> {
        if texels
            .chunks_exact(2)
            .any(|texel| u16::from_le_bytes([texel[0], texel[1]]) >= 0x7c00)
        {
            return Err("expected finite nonnegative R16Float extinction".to_owned());
        }
        let [width, height, depth_or_array_layers] = self.dims;
        let mut image = Image::new(
            Extent3d {
                width,
                height,
                depth_or_array_layers,
            },
            TextureDimension::D3,
            texels,
            TextureFormat::R16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::linear();
        Ok(image)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Placement {
    origin: DVec3,
    local_from_planet: DMat3,
    pub size: Vec3,
}

impl Placement {
    pub(super) fn palm_coast(size: Vec3, altitude: f64, distance: f64) -> Self {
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
        let up = (spawn + forward * (distance / RADIUS)).normalize();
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

pub(super) fn load(
    source: CloudSource,
    device: Option<&RenderDevice>,
    adapter: Option<&RenderAdapterInfo>,
) -> (Image, Placement) {
    match load_volume(source, device, adapter) {
        Ok(volume) => volume,
        Err(error) => panic!("Could not load reference cloud: {error}"),
    }
}

fn load_volume(
    source: CloudSource,
    device: Option<&RenderDevice>,
    adapter: Option<&RenderAdapterInfo>,
) -> Result<(Image, Placement), String> {
    let disney = source == CloudSource::Disney;
    let (path, distance, limits) = if disney {
        let lod = std::env::var("IGOR_CLOUD_DISNEY_LOD").unwrap_or_else(|_| "quarter".into());
        if !matches!(
            lod.as_str(),
            "full" | "half" | "quarter" | "eighth" | "sixteenth"
        ) {
            return Err(format!("unknown IGOR_CLOUD_DISNEY_LOD {lod:?}"));
        }
        let directory = std::env::var_os("IGOR_CLOUD_DISNEY_DIR").map_or_else(
            || PathBuf::from("target/colibri-disney/volumes"),
            PathBuf::from,
        );
        let limits = device
            .ok_or("Disney mode requires a render device")?
            .limits();
        (
            directory.join(format!("{lod}.volume")),
            3_300.0,
            Some(limits),
        )
    } else {
        let path = std::env::var_os("IGOR_CLOUD_LES_PATH").map_or_else(
            || PathBuf::from("target/colibri-les/cloud.les"),
            PathBuf::from,
        );
        (path, 1_400.0, None)
    };
    let mut file = fs::File::open(&path).map_err(|error| {
        let converter = if disney {
            "prepare_colibri_disney.py"
        } else {
            "prepare_colibri_les.py"
        };
        format!("{}: {error}. Run tools/{converter} first.", path.display())
    })?;
    let handle_error = |error: io::Error| format!("{}: {error}", path.display());
    let mut bytes = [0; HEADER_BYTES];
    file.read_exact(&mut bytes).map_err(handle_error)?;
    let max_axis = limits
        .as_ref()
        .map_or(256, |limits| limits.max_texture_dimension_3d);
    let header = Header::parse(&bytes, source, max_axis)?;
    if file.metadata().map_err(handle_error)?.len() != HEADER_BYTES as u64 + header.bytes {
        return Err("invalid texture payload length".to_owned());
    }
    if let Some(limits) = limits {
        check_disney_budget(header, adapter, limits.max_buffer_size)?;
    }
    let mut texels = vec![0; usize::try_from(header.bytes).map_err(|error| error.to_string())?];
    file.read_exact(&mut texels).map_err(handle_error)?;
    let image = header.image(texels)?;
    let [x, y, z] = header.dims;
    info!(
        "Reference cloud: {} ({x}×{y}×{z} R16Float, {} texel bytes, {} m)",
        path.display(),
        header.bytes,
        header.size
    );
    Ok((
        image,
        Placement::palm_coast(header.size, header.altitude, distance),
    ))
}

fn check_disney_budget(
    header: Header,
    adapter: Option<&RenderAdapterInfo>,
    max_buffer_size: u64,
) -> Result<(), String> {
    let free_vram = adapter.and_then(available_vram);
    let requested = match std::env::var("IGOR_CLOUD_DISNEY_BUDGET_MIB") {
        Ok(value) => value
            .parse::<u32>()
            .ok()
            .filter(|value| *value > 0)
            .map(u64::from)
            .ok_or("IGOR_CLOUD_DISNEY_BUDGET_MIB must be a positive integer")?,
        Err(std::env::VarError::NotPresent) => {
            if free_vram.is_some() {
                2048
            } else {
                256
            }
        }
        Err(error) => return Err(error.to_string()),
    };
    // Allow for device tile padding as well as the linear transfer rows.
    let [x, y, z] = header.dims.map(u64::from);
    let tiled = 2 * x.next_multiple_of(32) * y.next_multiple_of(32) * z.next_multiple_of(32);
    let allocation = tiled.next_multiple_of(64 * 1024);
    if allocation > requested * MIB {
        return Err(format!(
            "texture needs approximately {:.1} MiB, exceeding the {requested} MiB Disney budget. Choose a smaller LOD.",
            allocation as f64 / MIB as f64
        ));
    }
    let staging = (2 * x).next_multiple_of(256) * y * z;
    if staging > max_buffer_size {
        return Err(
            "texture upload exceeds the device's buffer-size limit. Choose a smaller LOD.".into(),
        );
    }
    // AMD exposes device-local VRAM usage in Linux sysfs. Reserve room for
    // both the upload and the scene based on the adapter Bevy selected.
    if let Some(free) = free_vram {
        let required = allocation + staging + 512 * MIB;
        if required > free {
            return Err(format!(
                "texture, upload and scene reserve need {:.0} MiB with {:.0} MiB VRAM free. Choose a smaller LOD.",
                required as f64 / MIB as f64,
                free as f64 / MIB as f64
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn available_vram(adapter: &RenderAdapterInfo) -> Option<u64> {
    let directory = PathBuf::from("/sys/bus/pci/devices").join(&adapter.device_pci_bus_id);
    let read = |property| {
        fs::read_to_string(directory.join(property))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    Some(read("mem_info_vram_total")?.saturating_sub(read("mem_info_vram_used")?))
}

#[cfg(not(target_os = "linux"))]
fn available_vram(_: &RenderAdapterInfo) -> Option<u64> {
    None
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
        let bytes: [u8; HEADER_BYTES] = bytes.try_into().unwrap();
        let header = Header::parse(&bytes, CloudSource::Les, 256).unwrap();
        let image = header.image(vec![0; header.bytes as usize]).unwrap();
        let placement = Placement::palm_coast(header.size, header.altitude, 1_400.0);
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
        assert!(Header::parse(&bytes, CloudSource::Disney, 256).is_err());
        assert!(Header::parse(&bytes, CloudSource::Les, 1).is_err());
    }
}
