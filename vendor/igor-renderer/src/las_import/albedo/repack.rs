use super::Samples;
use crate::dense_points::Cloud;
use crate::las_import::{to_colibri, Export, Result, LOD0, PAGE_BLOCKS, PAGE_POINTS};
use glam::{DVec3, Vec3};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn read_u32(reader: &mut impl Read) -> Result<u32> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn cache_header(reader: &mut impl Read) -> Result<f32> {
    let mut magic = [0; 8];
    reader.read_exact(&mut magic)?;
    if &magic != b"IGP00001" || read_u32(reader)? as usize != LOD0 {
        return Err("invalid source IGP header".into());
    }
    let spacing = f32::from_bits(read_u32(reader)?);
    if !spacing.is_finite() || spacing <= 0.0 {
        return Err("invalid source IGP spacing".into());
    }
    Ok(spacing)
}

fn verify_geometry(old: &Path, new: &Path) -> Result<Vec<usize>> {
    let mut source = BufReader::with_capacity(2 * 1024 * 1024, File::open(old)?);
    let source_spacing = cache_header(&mut source)?;
    let mut bytes = Vec::new();
    let (spacing, counts) = crate::packed_cache::load(
        new,
        LOD0,
        PAGE_POINTS,
        PAGE_BLOCKS,
        |level, points, blocks, _| {
            if read_u32(&mut source)? as usize != level
                || read_u32(&mut source)? as usize != points.len()
                || read_u32(&mut source)? as usize != blocks.len()
            {
                return Err("repacked page layout differs from source geometry".into());
            }
            let mut palette = [0; 1024];
            source.read_exact(&mut palette)?;
            bytes.resize(4 * points.len(), 0);
            source.read_exact(&mut bytes)?;
            if !bytes.chunks_exact(4).zip(points).all(|(a, b)| {
                u32::from_le_bytes(a.try_into().unwrap()) & 0x00ff_ffff == b & 0x00ff_ffff
            }) {
                return Err("repacked point coordinates differ from source geometry".into());
            }
            let packed_blocks: &[u8] = bytemuck::cast_slice(blocks);
            bytes.resize(packed_blocks.len(), 0);
            source.read_exact(&mut bytes)?;
            if bytes != packed_blocks {
                return Err("repacked bounds or block metadata differ from source geometry".into());
            }
            Ok(())
        },
    )?;
    if spacing != source_spacing
        || read_u32(&mut source)? != u32::MAX
        || source.read(&mut [0])? != 0
    {
        return Err("repacked cache spacing or length differs from source".into());
    }
    Ok(counts)
}

fn manifest_value<'a>(manifest: &'a str, key: &str) -> Result<&'a str> {
    manifest
        .lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
        .ok_or_else(|| format!("missing {key} in source manifest").into())
}

fn bounds_origin(manifest: &str) -> Result<DVec3> {
    let origin: Vec<f64> = manifest_value(manifest, "las_bounds_origin")?
        .trim_matches(['[', ']'])
        .split(',')
        .map(|v| v.trim().parse())
        .collect::<std::result::Result<_, _>>()?;
    let origin = DVec3::from_array(origin.try_into().map_err(|_| "invalid LAS bounds origin")?);
    if !origin.is_finite() {
        return Err("invalid LAS bounds origin".into());
    }
    Ok(origin)
}

/// Pack an already previewed RGB reconstruction. The source IGP's point
/// coordinates, blocks, spacing and LODs must compare equal before publication.
pub fn rebuild(source: &Path, output: &Path) -> Result<()> {
    for name in ["front.png", "side.png", "detail.png"] {
        if !output.join(name).is_file() {
            return Err(format!("missing reconstruction preview {name}").into());
        }
    }
    if !cfg!(target_endian = "little") {
        return Err("IGP imports require little endian".into());
    }
    let target = output.join("model.igp");
    let source_igp = source.join("model.igp");
    if target.exists() {
        return Err(format!("{} already exists", target.display()).into());
    }
    let samples = Samples::open(&output.join("samples.iglas"))?;
    let manifest = fs::read_to_string(source.join("manifest.txt"))?;
    let origin = bounds_origin(&manifest)?;
    let spacing = cache_header(&mut File::open(&source_igp)?)?;
    let scale: f32 = manifest_value(&manifest, "colibri_uniform_scale")?.parse()?;
    if !scale.is_finite() || scale <= 0.0 {
        return Err("invalid packed scale".into());
    }
    // Keep the importer's arithmetic order for exact quantized coordinates.
    let local = |p: crate::las_import::Sample| {
        (DVec3::from_array(p.xyz.map(f64::from)) * samples.scale + (samples.offset - origin))
            .as_vec3()
    };
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &p in &samples.records[..samples.measured] {
        let q = to_colibri(local(p));
        lo = lo.min(q);
        hi = hi.max(q);
    }
    let mapping = Export {
        lo,
        hi,
        scale,
        rgb_shift: 8,
    };
    let extent = (hi - lo) * scale;
    let center = extent * 0.5;
    let mut bins = (0..64 * 64 * 32).map(|_| Vec::new()).collect::<Vec<_>>();
    for p in samples.records {
        mapping.push_local(&mut bins, local(p), p.rgb, center);
    }
    let cloud = Cloud {
        bins,
        count: LOD0,
        center,
        height: extent.y,
        spacing,
    };
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let staged = output.join(format!(".model-{}-{stamp}.igp", std::process::id()));
    let result = (|| -> Result<()> {
        crate::packed_cache::save_cloud(&staged, cloud, PAGE_POINTS, PAGE_BLOCKS)?;
        let counts = verify_geometry(&source_igp, &staged)?;
        let mut metadata = File::create(output.join("manifest.txt"))?;
        metadata.write_all(manifest.as_bytes())?;
        writeln!(metadata, "rgb_reconstruction=point-albedo-v1\nrgb_source_cache={}\ngeometry_verified_lods={counts:?}", source.display())?;
        metadata.sync_all()?;
        // A concurrent run can publish only one verified result.
        fs::hard_link(&staged, &target)?;
        println!(
            "{}: verified identical packed geometry at all LODs {counts:?}",
            target.display()
        );
        Ok(())
    })();
    let _ = fs::remove_file(staged);
    result
}
