# Colibri Water V1 — coverage experiment

Based exactly on pre-cloud commit 1f6514d. No changes to clouds, forests, terrain, or shadows.

Default on this experimental branch: IGOR_WATER_V1=1 (or omit the variable). IGOR_WATER_V1=0 selects the old water coverage, foam and ballistic spray. No added GPU allocations or binding layout changes. The old spray plane stores nearest candidate depth for nearby subpixel neighbors in V1; the direct point plane remains authoritative. Missing pixels validate candidate depth against the actual displaced wave, bathymetry and opaque depth, with the original bracketed interpolation as fallback. The render output remains a point list. This does not guarantee complete coverage of all wave silhouettes; extra atomic writes and validation can cost GPU time.

The regular airborne spray rows are deliberately disabled in V1 to isolate the arc artifact. Surface foam adds material-space breakup and a compression-driven offshore source. This is still instantaneous shading, not yet persistent advected foam or true breaking wave fluid simulation. Existing reflection and refraction are unchanged.

Validation: cargo check -p world-client; run identical saved pose, F2 to freeze celestial lighting if desired, compare IGOR_WATER_V1=0 and 1. Inspect calm and storm surf, near-water grazing angles, coastal terrain silhouettes, and FPS. No build/GPU verification in the authoring session. Future stages (separate commits after validation): scene reflections, refraction improvements, persistent foam, local shallow-water simulation.

## Optional V2 curling lip

Set IGOR_WATER_V2=1 (with V1 enabled). Default V1 is unchanged. The new pass refines carrier crest seeds toward a local directional height maximum, selects shallow breaking crests, and generates a parametric overturning point sheet whose forward coordinate reverses near the tip. It uses a third depth/foam plane (4 extra bytes per viewport pixel), bounded point coverage, and existing water optics with normals estimated from nearby lip depth. The attached portion remains water, while the falling portion is increasingly foamy. Main-surface foam strength is reduced in this mode. This is a geometric approximation, not a physical fluid solver. Foam is not persistent yet. There may still be holes and incorrect silhouettes; no runtime validation performed. Test against V1 with identical pose and storm. Disable with IGOR_WATER_V2=0 without changing other flags.
