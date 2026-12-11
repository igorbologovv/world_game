//! Planetary cloud sunlight shared by every lit surface: the Bevy-facing
//! contract of Colibri's cloud lighting (`igor_renderer::cloud_light`).
//!
//! Colibri owns the field: its baker
//! (`igor_renderer::cloud_tree::CloudSunlight`) places the cascades, bakes
//! the clouds' optical depth toward the sun once per frame before any
//! surface pass, owns the GPU textures and implements their evaluation
//! (`igor_renderer::cloud_light::CLOUD_LIGHT_CORE_WGSL`). This module is
//! plain data for Bevy consumers: the terrain's cloud adapter publishes
//! [`CloudSunlight`] each frame and registers Colibri's textures in the
//! render world under its two image handles, so Bevy materials bind them
//! like any image and Colibri renderers driven from Bevy find them there.
//!
//! * `map`: two nested sun-space cascades. Texel `(r, g, b, a)` holds the
//!   optical depth `tau` of the whole sun ray through the clouds, and, with
//!   `w = 1 - exp(-tau)`, the opacity-weighted first and second moments
//!   `w * z` and `w * z²` (km) of where along the ray that depth lies,
//!   measured toward the sun from the plane through the placement origin,
//!   and `w` itself.
//! * `irradiance`: the same cascades reduced to 16x16-texel tiles: mean
//!   transmission of diffuse skylight through the clouds, mean fraction of
//!   the horizontal sun irradiance that the clouds scatter down as diffuse
//!   light, mean direct transmittance and mean vertical optical depth.
//!
//! `assets/shaders/cloud_sunlight.wesl` applies Colibri's evaluation to
//! Bevy's PBR: direct sunlight (diffuse and specular) is scaled by the
//! transmittance, diffuse skylight by the sky transmission, and the
//! scattered sunlight is added as a separate diffuse term. When the layout
//! is inactive (`sun.w == 0`) every consumer lights exactly as without
//! clouds. Without the resource (`IGOR_CLOUD_LIGHTING=0`) nothing is baked.

use bevy::{math::DVec3, prelude::*, render::render_resource::{ShaderType, TextureFormat}};

/// The producer places the field in `PostUpdate` within this set; material
/// owners bind its handles after it.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CloudSunlightSystems;

/// Nested sun-space cascades, finest first.
pub const CLOUD_SUNLIGHT_CASCADES: usize = 2;
/// Map texels per irradiance texel along each side.
pub const CLOUD_SUNLIGHT_TILE: u32 = 16;

/// Render-space layout of the field for material shaders: Colibri's
/// `CloudLightUniform` (`CloudLightLayout` in WGSL).
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub struct CloudSunlightLayout {
    /// Per cascade: render-space centre on the sun-space plane (XYZ) and
    /// half side in metres (W).
    pub cascades: [Vec4; CLOUD_SUNLIGHT_CASCADES],
    /// Unit sun-space X axis (XYZ); W unused.
    pub axis_x: Vec4,
    /// Unit sun-space Y axis (XYZ); W unused.
    pub axis_y: Vec4,
    /// Unit direction toward the sun (XYZ) and 1 when the field is active,
    /// 0 for lighting without clouds (W).
    pub sun: Vec4,
    /// Render-space planet centre (XYZ) and the height above a receiver at
    /// which its diffuse cloud light is gathered, metres (W).
    pub planet: Vec4,
}

/// One cascade in sun-space coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CloudSunlightCascade {
    /// Centre (X, Y) relative to the placement origin, metres.
    pub center: [f64; 2],
    /// Half side, metres.
    pub half_extent: f64,
}

/// Planet-fixed placement of the field (Colibri's `CloudLightPlacement`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CloudSunlightPlacement {
    /// Whether the field holds this frame's clouds. Inactive consumers
    /// light as without clouds.
    pub active: bool,
    /// Planet-centred origin of the sun-space plane, metres.
    pub origin: DVec3,
    /// Unit sun-space X and Y axes.
    pub axes: [DVec3; 2],
    /// Unit direction toward the sun.
    pub sun: DVec3,
    /// Cascades, finest first.
    pub cascades: [CloudSunlightCascade; CLOUD_SUNLIGHT_CASCADES],
    /// Height above a receiver at which its diffuse cloud light is
    /// gathered, metres.
    pub gather_height: f64,
}

/// The shared field. See the module documentation.
#[derive(Resource, Clone)]
pub struct CloudSunlight {
    /// Sun-space cascades (2D array, [`CloudSunlight::FORMAT`]), resolved
    /// in the render world to Colibri's texture.
    pub map: Handle<Image>,
    /// Coarse irradiance tiles (2D array, [`CloudSunlight::FORMAT`]),
    /// resolved in the render world to Colibri's texture.
    pub irradiance: Handle<Image>,
    /// The render-space [`CloudSunlight::layout`] as six `Rgba32Float`
    /// texels in a row, resolved in the render world to Colibri's texture
    /// and rewritten every frame, so materials bind it once.
    pub layout_texture: Handle<Image>,
    /// Requested map texels per side.
    pub resolution: u32,
    /// Planet-fixed placement of this frame.
    pub placement: CloudSunlightPlacement,
    /// The placement in this frame's floating-origin render space.
    pub layout: CloudSunlightLayout,
}

impl CloudSunlight {
    /// Texture format of both textures.
    pub const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

    /// An inactive field of `resolution` texels per cascade side whose
    /// image handles are reserved for the textures Colibri registers in the
    /// render world. No image is allocated on the Bevy side.
    pub fn new(images: &Assets<Image>, resolution: u32) -> Self {
        Self {
            map: images.reserve_handle(),
            irradiance: images.reserve_handle(),
            layout_texture: images.reserve_handle(),
            resolution,
            placement: CloudSunlightPlacement::default(),
            layout: CloudSunlightLayout::default(),
        }
    }
}
