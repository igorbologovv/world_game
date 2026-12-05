//! LES cumulus shape library written by `tools/prepare_colibri_les_library.py`.
//!
//! Shapes are derived from Fabian Jakub and Philipp Gregor (2022), UCLA-LES
//! shallow cumulus dataset with 3D cloud output data, LMU Munich,
//! DOI 10.57970/5d0k9-q2n86, under CC BY 4.0. See the JSON sidecar.

use bevy::math::UVec3;

const MAGIC: &[u8; 8] = b"COLLIB01";
const HEADER: usize = 8 + 4 * 4 + 3 * 4;
const RECORD: usize = 12 * 4;
/// Relative path of the library below the asset directory.
pub(in crate::clouds) const PATH: &str = "clouds/les_cumulus_library.bin";

/// One cloud of the library, in its atlas box with one empty border texel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::clouds) struct Shape {
    /// First texel of the padded box in the atlas.
    pub origin: UVec3,
    /// Padded box size in texels.
    pub size: UVec3,
    /// Extinction (1/m) of an atlas value of 1.
    pub peak: f32,
    /// Diameter of the circle with the projected area (m).
    pub diameter: f32,
    /// Liquid depth (m).
    pub depth: f32,
    /// Height of the lowest liquid above the LES field's common base (m).
    pub base: f32,
    /// Projected area (m²).
    pub area: f32,
    /// Mean vertical optical depth over the projected area.
    pub tau: f32,
}

/// All shapes and their R8 extinction atlas.
pub(in crate::clouds) struct Library {
    pub shapes: Vec<Shape>,
    pub atlas: UVec3,
    /// Texel edge (m), the same on all three axes.
    pub voxel: f32,
    /// Atlas texels, x fastest, then y and z.
    pub texels: Vec<u8>,
}

impl Library {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return Err("not a COLLIB01 cloud library".into());
        }
        let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let float = |i: usize| f32::from_bits(word(i));
        let count = word(8) as usize;
        let atlas = UVec3::new(word(12), word(16), word(20));
        let (voxel, vertical) = (float(24), float(28));
        if voxel != vertical || !(voxel > 0.0) {
            return Err("expected cubic voxels".into());
        }
        let payload = HEADER + count * RECORD;
        let volume = atlas.x as usize * atlas.y as usize * atlas.z as usize;
        if bytes.len() != payload + volume {
            return Err(format!(
                "expected {} bytes, found {}",
                payload + volume,
                bytes.len()
            ));
        }
        let shapes = (0..count)
            .map(|i| {
                let at = HEADER + i * RECORD;
                let shape = Shape {
                    origin: UVec3::new(word(at), word(at + 4), word(at + 8)),
                    size: UVec3::new(word(at + 12), word(at + 16), word(at + 20)),
                    peak: float(at + 24),
                    diameter: float(at + 28),
                    depth: float(at + 32),
                    base: float(at + 36),
                    area: float(at + 40),
                    tau: float(at + 44),
                };
                let end = shape.origin + shape.size;
                if end.cmpgt(atlas).any() || shape.size.cmplt(UVec3::splat(3)).any() {
                    return Err(format!("shape {i} lies outside the atlas"));
                }
                if !(shape.peak > 0.0 && shape.diameter > 0.0 && shape.area > 0.0) {
                    return Err(format!("shape {i} has no extinction"));
                }
                Ok(shape)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            shapes,
            atlas,
            voxel,
            texels: bytes[payload..].to_vec(),
        })
    }

    /// Mean extinction inside cloud (1/m): optical depth per meter of depth,
    /// weighted by projected area. Used by the statistical horizon band.
    pub fn mean_extinction(&self) -> f32 {
        let (tau, volume) = self.shapes.iter().fold((0.0, 0.0), |(tau, volume), s| {
            (tau + s.tau * s.area, volume + s.depth * s.area)
        });
        if volume > 0.0 { tau / volume } else { 0.0 }
    }

    /// Indices of the shapes whose diameter lies in `[low, high)`.
    pub fn octave(&self, low: f32, high: f32) -> Vec<u32> {
        (0..self.shapes.len() as u32)
            .filter(|&i| (low..high).contains(&self.shapes[i as usize].diameter))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_library_parses_and_covers_every_level() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/clouds/les_cumulus_library.bin"
        );
        let library = Library::parse(&std::fs::read(path).unwrap()).unwrap();
        assert!(library.shapes.len() > 100);
        assert_eq!(library.voxel, 25.0);
        for (low, high) in super::super::placement::OCTAVES {
            assert!(library.octave(low, high).len() >= 8, "{low}-{high}");
        }
        // Each box keeps an empty border, so filtering never bleeds.
        let s = library.shapes[0];
        let at = |x: u32, y: u32, z: u32| {
            library.texels[(x + library.atlas.x * (y + library.atlas.y * z)) as usize]
        };
        for x in 0..s.size.x {
            for y in 0..s.size.y {
                assert_eq!(at(s.origin.x + x, s.origin.y + y, s.origin.z), 0);
            }
        }
        let extinction = library.mean_extinction();
        assert!((0.003..0.2).contains(&extinction), "{extinction}");
    }

    /// A cloud cut by the LES domain edge shows a flat dense wall on one
    /// side face (seen in game as straight vertical edges). Natural clouds
    /// taper: the plane next to a side face holds far less dense area than
    /// the widest cross-section.
    #[test]
    fn committed_shapes_have_no_cut_walls() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/clouds/les_cumulus_library.bin"
        );
        let library = Library::parse(&std::fs::read(path).unwrap()).unwrap();
        let a = library.atlas;
        for (i, s) in library.shapes.iter().enumerate() {
            if s.diameter < 200.0 {
                continue;
            }
            let at = |x: u32, y: u32, z: u32| {
                library.texels[(s.origin.x + x + a.x * (s.origin.y + y + a.y * (s.origin.z + z)))
                    as usize]
            };
            let mut peak = 0;
            for z in 0..s.size.z {
                for y in 0..s.size.y {
                    for x in 0..s.size.x {
                        peak = peak.max(at(x, y, z));
                    }
                }
            }
            let dense = |x: u32, y: u32, z: u32| u32::from(at(x, y, z) as f32 > 0.2 * peak as f32);
            let plane = |axis: usize, k: u32| -> u32 {
                let mut n = 0;
                for z in 0..s.size.z {
                    for y in 0..s.size.y {
                        for x in 0..s.size.x {
                            if [x, y][axis] == k {
                                n += dense(x, y, z);
                            }
                        }
                    }
                }
                n
            };
            for axis in 0..2 {
                let len = [s.size.x, s.size.y][axis];
                let widest = (0..len).map(|k| plane(axis, k)).max().unwrap().max(1);
                for k in [1, len - 2] {
                    let share = plane(axis, k) as f32 / widest as f32;
                    assert!(share < 0.6, "shape {i} has a cut wall on axis {axis}: {share:.2}");
                }
            }
        }
    }

    #[test]
    fn rejects_truncated_files() {
        assert!(Library::parse(b"COLLIB01").is_err());
        assert!(Library::parse(&[0; 64]).is_err());
    }
}
