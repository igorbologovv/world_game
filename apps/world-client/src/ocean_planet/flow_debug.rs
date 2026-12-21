//! An x-ray overlay of the solved flow network exported by the
//! analytical-deformation demonstration: routed paths, the water edges of
//! every section, sources, terminals, confluences, lakes with their spill
//! points and storage, the water balance, and a readout of the section
//! under the screen centre. The overlay never routes water.

use bevy::{
    gizmos::config::{GizmoConfig, GizmoConfigGroup, GizmoLineConfig},
    math::DVec3,
    prelude::*,
};
use igor_renderer::planet_generation::hydrology::landscape::EvolvedSurface;
use std::{fs, path::Path};
use world_water::OceanPlanetCamera;

/// Bevy's built-in UI font covers ASCII only, so labels spell m³/s as m^3/s.
const UNIT: &str = "m^3/s";
const HEADER: &str = "kind,path,other,u,v,bed_m,water_m,depth_m,discharge_m3_s,velocity_m_s,width_m,froude,storage_m3,spill_m,loss_m3_s,outflow_m3_s,left_u,left_v,right_u,right_v";

/// One hydraulic section.
#[derive(Clone, Copy)]
struct Section {
    point: DVec3,
    left: DVec3,
    right: DVec3,
    bed: f64,
    water: f64,
    depth: f64,
    discharge: f64,
    velocity: f64,
    width: f64,
    froude: f64,
    lake: usize,
}

impl Section {
    fn readout(&self, label: &str) -> String {
        format!(
            "{label}\nbed {:.3} m   water {:.3} m   depth {:.3} m\nQ {:.3} {UNIT}   V {:.3} m/s   width {:.2} m   Fr {:.2}{}",
            self.bed,
            self.water,
            self.depth,
            self.discharge,
            self.velocity,
            self.width,
            self.froude,
            if self.lake > 0 { format!("\nponded in lake L{}", self.lake) } else { String::new() }
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkerKind {
    Source,
    Ocean,
    Boundary,
    Inflow,
    Confluence,
    Lake,
    Spill,
}

struct Marker {
    kind: MarkerKind,
    id: usize,
    other: usize,
    point: DVec3,
    section: Section,
    incoming: Vec<f64>,
    storage: f64,
    spill: f64,
    loss: f64,
    outflow: f64,
}

impl Marker {
    fn label(&self) -> String {
        let s = &self.section;
        match self.kind {
            MarkerKind::Source => format!("S{}  {:.2} {UNIT}", self.id, s.discharge),
            MarkerKind::Ocean => format!("P{} to sea  {:.4} {UNIT}", self.id, s.discharge),
            MarkerKind::Boundary => format!("P{} leaves window  {:.4} {UNIT}", self.id, s.discharge),
            MarkerKind::Inflow => format!("P{} into L{}  {:.2} {UNIT}", self.id, self.other, s.discharge),
            MarkerKind::Confluence => {
                let upstream = self.incoming.iter().sum::<f64>();
                let mut terms = vec![format!("{:.2}", s.discharge - upstream)];
                terms.extend(self.incoming.iter().map(|q| format!("{q:.2}")));
                format!("{} = {:.2} {UNIT}  water {:.3} m", terms.join(" + "), s.discharge, s.water)
            }
            MarkerKind::Lake => {
                if self.storage < 1.0 {
                    format!("L{} pond  level {:.3} m  spill {:.3} m", self.id, s.water, self.spill)
                } else {
                    format!(
                        "L{}  level {:.3} m  spill {:.3} m  bed {:.2} m\nstorage {:.0} m^3  area {:.0} m^2\nin {:.4}  evaporation {:.6}  out {:.4} {UNIT}",
                        self.id, s.water, self.spill, s.bed, self.storage, s.width, s.discharge, self.loss, self.outflow
                    )
                }
            }
            MarkerKind::Spill => format!("L{} spill {:.3} m  (+{:.3} m head)", self.id, s.bed, s.water - s.bed),
        }
    }

    fn color(&self) -> Color {
        match self.kind {
            MarkerKind::Source => Color::srgb(0.1, 1.0, 0.22),
            MarkerKind::Ocean | MarkerKind::Boundary => Color::srgb(1.0, 0.15, 0.12),
            MarkerKind::Inflow => Color::srgb(0.45, 0.7, 1.0),
            MarkerKind::Confluence => Color::srgb(1.0, 0.9, 0.14),
            MarkerKind::Lake => Color::srgb(0.3, 0.75, 1.0),
            MarkerKind::Spill => Color::srgb(1.0, 0.45, 0.95),
        }
    }

    /// Labelled on screen (tiny ponds are marked but not labelled).
    fn labelled(&self) -> bool {
        !matches!(self.kind, MarkerKind::Spill | MarkerKind::Inflow) || self.storage >= 1.0
    }
}

#[derive(Resource)]
pub(super) struct FlowDebug {
    enabled: bool,
    paths: Vec<Vec<Section>>,
    lakes: Vec<Vec<Section>>,
    markers: Vec<Marker>,
    balance: Option<[f64; 6]>,
}

fn parse(field: &str, line: usize) -> Result<f64, String> {
    field.parse().map_err(|_| format!("invalid flow debug record at line {line}"))
}

impl FlowDebug {
    pub(super) fn load(dir: &Path, landscape: &EvolvedSurface, radius: f64, enabled: bool) -> Result<Option<Self>, String> {
        let file = dir.join("flow-debug.csv");
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", file.display())),
        };
        let mut lines = text.lines().enumerate().peekable();
        if lines.next().and_then(|(_, line)| line.strip_prefix("# ")) != Some(landscape.namespace()) {
            return Err("flow debug data belongs to a different saved landscape".into());
        }
        let mut balance = None;
        if let Some((n, line)) = lines.peek().copied() {
            if let Some(values) = line.strip_prefix("# balance,") {
                let v: Vec<f64> = values.split(',').map(|f| parse(f, n + 1)).collect::<Result<_, _>>()?;
                balance = <[f64; 6]>::try_from(v).ok();
                lines.next();
            }
        }
        if lines.next().map(|(_, line)| line) != Some(HEADER) {
            return Err("flow debug data needs hydraulic sections; regenerate the analytical demonstration".into());
        }
        let lattice = landscape.lattice();
        let at = |u: f64, v: f64, h: f64| DVec3::from_array(lattice.point(u, v).to_array()) * (radius + h);
        let inside = |u: f64, v: f64| (0.0..=(lattice.columns() - 1) as f64).contains(&u) && (0.0..=(lattice.rows() - 1) as f64).contains(&v);
        let mut paths: Vec<Vec<Section>> = Vec::new();
        let mut lakes: Vec<Vec<Section>> = Vec::new();
        let mut markers = Vec::new();
        let mut joins = Vec::new();
        for (index, line) in lines {
            let n = index + 1;
            let error = || format!("invalid flow debug record at line {n}");
            let fields: Vec<&str> = line.split(',').collect();
            if fields.len() != 20 {
                return Err(error());
            }
            let id: usize = fields[1].parse().map_err(|_| error())?;
            let other: usize = fields[2].parse().map_err(|_| error())?;
            let f: Vec<f64> = fields[3..].iter().map(|x| parse(x, n)).collect::<Result<_, _>>()?;
            let (u, v) = (f[0], f[1]);
            if id == 0 || f.iter().any(|x| !x.is_finite()) || !inside(u, v) {
                return Err(error());
            }
            let section = Section {
                point: at(u, v, f[3].max(f[2])),
                left: if inside(f[13], f[14]) { at(f[13], f[14], f[3]) } else { at(u, v, f[3]) },
                right: if inside(f[15], f[16]) { at(f[15], f[16], f[3]) } else { at(u, v, f[3]) },
                bed: f[2],
                water: f[3],
                depth: f[4],
                discharge: f[5],
                velocity: f[6],
                width: f[7],
                froude: f[8],
                lake: other,
            };
            let kind = match fields[0] {
                "point" | "lake_point" => {
                    let list = if fields[0] == "point" { &mut paths } else { &mut lakes };
                    if id > list.len() {
                        list.resize_with(id, Vec::new);
                    }
                    let mut s = section;
                    if fields[0] == "lake_point" {
                        s.lake = id;
                    }
                    list[id - 1].push(s);
                    continue;
                }
                "join" => {
                    joins.push((other, section.point, f[5]));
                    continue;
                }
                "source" => MarkerKind::Source,
                "ocean" => MarkerKind::Ocean,
                "boundary" => MarkerKind::Boundary,
                "inflow" => MarkerKind::Inflow,
                "confluence" => MarkerKind::Confluence,
                "lake" => MarkerKind::Lake,
                "spill" => MarkerKind::Spill,
                _ => return Err(error()),
            };
            markers.push(Marker { kind, id, other, point: section.point, section, incoming: Vec::new(), storage: f[9], spill: f[10], loss: f[11], outflow: f[12] });
        }
        if paths.iter().all(Vec::is_empty) {
            return Err("flow debug data has no paths".into());
        }
        for marker in &mut markers {
            if marker.kind == MarkerKind::Confluence {
                marker.incoming = joins.iter().filter(|(r, p, _)| *r == marker.id && p.distance(marker.point) < 1e-5).map(|(_, _, q)| *q).collect();
                if marker.incoming.is_empty() {
                    return Err("confluence is missing its incoming discharge".into());
                }
            }
        }
        // A lake's storage decides whether its inflow and spill markers
        // carry labels.
        let storage: Vec<(usize, f64)> = markers.iter().filter(|m| m.kind == MarkerKind::Lake).map(|m| (m.id, m.storage)).collect();
        for m in &mut markers {
            let lake = match m.kind {
                MarkerKind::Spill => m.id,
                MarkerKind::Inflow => m.other,
                _ => continue,
            };
            m.storage = storage.iter().find(|s| s.0 == lake).map_or(0.0, |s| s.1);
        }
        Ok(Some(Self { enabled, paths, lakes, markers, balance }))
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
struct FlowLines;

#[derive(Component)]
struct Legend;

#[derive(Component)]
struct Probe;

#[derive(Component)]
struct MarkerLabel(usize);

pub(super) fn install(app: &mut App, debug: FlowDebug) {
    app.insert_resource(debug)
        .insert_gizmo_config(FlowLines, GizmoConfig { depth_bias: -1.0, line: GizmoLineConfig { width: 2.5, ..default() }, ..default() })
        .add_systems(PostStartup, legend)
        .add_systems(Update, toggle)
        .add_systems(PostUpdate, draw.after(bevy::transform::TransformSystems::Propagate));
}

fn panel(text: String, color: Color, camera: Entity, node: Node, visible: bool) -> impl Bundle {
    (
        Text::new(text),
        TextFont { font_size: FontSize::Px(15.0), ..default() },
        TextColor(color),
        bevy::ui::UiTargetCamera(camera),
        BackgroundColor(Color::srgba(0.02, 0.025, 0.03, 0.84)),
        node,
        if visible { Visibility::Visible } else { Visibility::Hidden },
    )
}

fn legend(mut commands: Commands, debug: Res<FlowDebug>, camera: Single<Entity, With<OceanPlanetCamera>>) {
    let count = |kind| debug.markers.iter().filter(|m| m.kind == kind).count();
    let lakes = debug.markers.iter().filter(|m| m.kind == MarkerKind::Lake);
    let (ponds, held) = lakes.fold((0, 0.0), |(n, v), m| (n + 1, v + m.storage));
    let balance = debug.balance.map_or(String::from("no balance record"), |b| {
        format!(
            "Supplied {:.4} = sea {:.4} + window edge {:.4}\n  + evaporation {:.6} + retained {:.4} {UNIT}  (residual {:.1e})",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    });
    commands.spawn((
        Legend,
        panel(
            format!(
                "FLOW DEBUG   [F5]\n{} paths | {} confluences | {} lakes holding {:.0} m^3\n{balance}\nGreen ring: source   Yellow diamond: confluence\nBlue square: lake pit   Magenta triangle: spill point\nRed X: leaves to sea or window   Thin blue: water edges\nCrosshair: section readout",
                debug.paths.iter().filter(|p| !p.is_empty()).count(),
                count(MarkerKind::Confluence),
                ponds,
                held
            ),
            Color::WHITE,
            *camera,
            Node { position_type: PositionType::Absolute, top: px(12.0), left: px(12.0), padding: UiRect::all(px(12.0)), ..default() },
            debug.enabled,
        ),
    ));
    commands.spawn((
        Probe,
        panel(
            String::new(),
            Color::srgb(0.85, 0.95, 1.0),
            *camera,
            Node { position_type: PositionType::Absolute, bottom: px(12.0), left: px(12.0), padding: UiRect::all(px(10.0)), ..default() },
            false,
        ),
    ));
    for (i, marker) in debug.markers.iter().enumerate() {
        commands.spawn((
            MarkerLabel(i),
            panel(marker.label(), marker.color(), *camera, Node { position_type: PositionType::Absolute, padding: UiRect::all(px(3.0)), ..default() }, false),
        ));
    }
}

fn toggle(keys: Res<ButtonInput<KeyCode>>, mut debug: ResMut<FlowDebug>, mut legend: Query<&mut Visibility, With<Legend>>) {
    if keys.just_pressed(KeyCode::F5) {
        debug.enabled = !debug.enabled;
        for mut visibility in &mut legend {
            *visibility = if debug.enabled { Visibility::Visible } else { Visibility::Hidden };
        }
    }
}

#[allow(clippy::type_complexity)]
fn draw(
    debug: Res<FlowDebug>,
    camera: Query<(&OceanPlanetCamera, &Camera, &GlobalTransform)>,
    mut gizmos: Gizmos<FlowLines>,
    mut labels: Query<(&MarkerLabel, &ComputedNode, &mut Node, &mut Visibility), Without<Probe>>,
    mut probe: Query<(&mut Text, &mut Visibility), (With<Probe>, Without<MarkerLabel>)>,
) {
    let Ok((eye, camera, transform)) = camera.single() else {
        return;
    };
    let eye = eye.0;
    let relative = |p: DVec3| (p - eye).as_vec3();
    let size = camera.logical_viewport_size();
    let screen = |p: DVec3| -> Option<Vec2> {
        let s = camera.world_to_viewport(transform, relative(p)).ok()?;
        let size = size?;
        (s.x >= 0.0 && s.y >= 0.0 && s.x <= size.x && s.y <= size.y).then_some(s)
    };
    // Place labels in marker order, moving each down past any label it
    // would overprint (sizes are last frame's layout).
    let mut placed: Vec<Rect> = Vec::new();
    let mut order: Vec<_> = labels.iter_mut().collect();
    order.sort_by_key(|(label, ..)| label.0);
    for (label, computed, mut node, mut visibility) in order {
        *visibility = Visibility::Hidden;
        let marker = &debug.markers[label.0];
        if !debug.enabled || !marker.labelled() {
            continue;
        }
        let (Some(p), Some(size)) = (screen(marker.point), size) else { continue };
        let extent = computed.size() * computed.inverse_scale_factor();
        let left = (p.x + 12.0).min(size.x - extent.x).max(0.0);
        let mut top = match marker.kind {
            MarkerKind::Ocean | MarkerKind::Boundary | MarkerKind::Spill => p.y + 8.0,
            MarkerKind::Lake => p.y + 14.0,
            _ => (p.y - 27.0).max(0.0),
        };
        for _ in 0..placed.len() {
            let rect = Rect::from_corners(Vec2::new(left, top), Vec2::new(left, top) + extent);
            match placed.iter().find(|r| !r.intersect(rect).is_empty()) {
                Some(r) => top = r.max.y + 2.0,
                None => break,
            }
        }
        placed.push(Rect::from_corners(Vec2::new(left, top), Vec2::new(left, top) + extent));
        node.left = px(left);
        node.top = px(top);
        *visibility = Visibility::Visible;
    }
    let Ok((mut text, mut probe_visibility)) = probe.single_mut() else { return };
    *probe_visibility = Visibility::Hidden;
    if !debug.enabled {
        return;
    }
    // Readout of the section nearest the screen centre.
    if let Some(size) = size {
        let centre = 0.5 * size;
        let nearest = debug
            .paths
            .iter()
            .enumerate()
            .flat_map(|(i, p)| p.iter().map(move |s| (format!("path P{}", i + 1), s)))
            .chain(debug.lakes.iter().enumerate().flat_map(|(i, p)| p.iter().map(move |s| (format!("lake L{} surface", i + 1), s))))
            .filter_map(|(name, s)| screen(s.point).map(|p| (p.distance(centre), name, s)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((d, name, s)) = nearest.filter(|n| n.0 < 60.0) {
            text.0 = s.readout(&format!("{name}  ({d:.0} px from centre)"));
            *probe_visibility = Visibility::Visible;
        }
        // Crosshair.
        if let Ok(ray) = camera.viewport_to_world(transform, centre) {
            let p = ray.origin + ray.direction * 25.0;
            let (r, u) = (transform.right().as_vec3() * 0.3, transform.up().as_vec3() * 0.3);
            gizmos.line(p - r, p + r, Color::WHITE);
            gizmos.line(p - u, p + u, Color::WHITE);
        }
    }
    let marker_size = |p: DVec3| (p.distance(eye) * 0.007).clamp(1.0, 10.0);
    let tangent_axes = |p: DVec3| {
        let radial = p.normalize();
        let east = DVec3::Y.cross(radial).normalize_or(radial.any_orthonormal_vector());
        (east, radial.cross(east))
    };
    let edge = Color::srgba(0.35, 0.65, 1.0, 0.85);
    for side in [|s: &Section| s.left, |s: &Section| s.right] {
        for path in debug.paths.iter().chain(&debug.lakes) {
            for w in path.windows(2) {
                if w[0].depth > 0.0 && w[1].depth > 0.0 {
                    gizmos.line(relative(side(&w[0])), relative(side(&w[1])), edge);
                }
            }
        }
    }
    let palette = [Color::srgb(0.20, 0.95, 1.0), Color::srgb(1.0, 0.55, 0.98), Color::srgb(0.95, 0.95, 1.0), Color::srgb(0.56, 0.78, 1.0)];
    for (index, path) in debug.paths.iter().enumerate() {
        let color = palette[index % palette.len()];
        let mut since_arrow = 20.0;
        for (i, w) in path.windows(2).enumerate() {
            gizmos.line(relative(w[0].point), relative(w[1].point), color);
            since_arrow += w[0].point.distance(w[1].point);
            if since_arrow < 35.0 {
                continue;
            }
            since_arrow = 0.0;
            let p = w[1].point;
            let from = path[..=i].iter().rev().map(|s| s.point).find(|q| q.distance(p) >= 3.0).unwrap_or(w[0].point);
            let forward = (p - from).normalize_or_zero();
            let side = p.normalize().cross(forward).normalize_or_zero();
            let size = marker_size(p) * 0.8;
            let tail = p - forward * size;
            for sign in [-1.0, 1.0] {
                gizmos.line(relative(p), relative(tail + side * size * 0.55 * sign), color);
            }
        }
    }
    for marker in &debug.markers {
        let p = marker.point;
        let size = marker_size(p);
        let (east, north) = tangent_axes(p);
        let color = marker.color();
        let polygon = |gizmos: &mut Gizmos<FlowLines>, points: &[DVec3]| {
            for i in 0..points.len() {
                gizmos.line(relative(points[i]), relative(points[(i + 1) % points.len()]), color);
            }
        };
        match marker.kind {
            MarkerKind::Source => {
                let ring: Vec<DVec3> = (0..16).map(|i| {
                    let theta = i as f64 * std::f64::consts::TAU / 16.0;
                    p + size * (east * theta.cos() + north * theta.sin())
                }).collect();
                polygon(&mut gizmos, &ring);
            }
            MarkerKind::Ocean | MarkerKind::Boundary => {
                for axis in [east + north, east - north] {
                    gizmos.line(relative(p - axis * size), relative(p + axis * size), color);
                }
            }
            MarkerKind::Inflow => {}
            MarkerKind::Confluence => {
                let s = size * 1.3;
                polygon(&mut gizmos, &[p + east * s, p + north * s, p - east * s, p - north * s]);
            }
            MarkerKind::Lake => {
                let s = size * 1.1;
                polygon(&mut gizmos, &[p + (east + north) * s, p + (north - east) * s, p - (east + north) * s, p + (east - north) * s]);
            }
            MarkerKind::Spill => {
                let s = size * 1.2;
                polygon(&mut gizmos, &[p + north * s, p - north * 0.5 * s + east * 0.87 * s, p - north * 0.5 * s - east * 0.87 * s]);
            }
        }
    }
}
