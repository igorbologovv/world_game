//! An x-ray overlay of the actual routed network exported by the
//! analytical-deformation demonstration. The overlay never routes water.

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkerKind {
    Source,
    Terminal,
    Confluence,
}

struct Marker {
    kind: MarkerKind,
    trace: usize,
    point: DVec3,
    discharge: f64,
    incoming: Vec<f64>,
}

impl Marker {
    fn label(&self) -> String {
        match self.kind {
            MarkerKind::Source => format!("S{}  {:.2} {UNIT}", self.trace, self.discharge),
            MarkerKind::Terminal => format!("T{}  {:.2} {UNIT}", self.trace, self.discharge),
            MarkerKind::Confluence => {
                let upstream = self.incoming.iter().sum::<f64>();
                let mut terms = vec![format!("{:.2}", self.discharge - upstream)];
                terms.extend(self.incoming.iter().map(|q| format!("{q:.2}")));
                format!("{} = {:.2} {UNIT}", terms.join(" + "), self.discharge)
            }
        }
    }

    fn color(&self) -> Color {
        match self.kind {
            MarkerKind::Source => Color::srgb(0.1, 1.0, 0.22),
            MarkerKind::Terminal => Color::srgb(1.0, 0.15, 0.12),
            MarkerKind::Confluence => Color::srgb(1.0, 0.9, 0.14),
        }
    }
}

#[derive(Resource)]
pub(super) struct FlowDebug {
    enabled: bool,
    paths: Vec<Vec<DVec3>>,
    markers: Vec<Marker>,
}

impl FlowDebug {
    pub(super) fn load(
        dir: &Path,
        landscape: &EvolvedSurface,
        radius: f64,
        enabled: bool,
    ) -> Result<Option<Self>, String> {
        let file = dir.join("flow-debug.csv");
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", file.display())),
        };
        let mut lines = text.lines();
        if lines.next().and_then(|line| line.strip_prefix("# ")) != Some(landscape.namespace()) {
            return Err("flow debug data belongs to a different saved landscape".into());
        }
        if lines.next() != Some("kind,trace,other,u,v,bed_m,discharge_m3_s") {
            return Err(
                "flow debug data needs network discharges; regenerate the analytical demonstration"
                    .into(),
            );
        }
        let lattice = landscape.lattice();
        let mut paths: Vec<Vec<DVec3>> = Vec::new();
        let mut markers = Vec::new();
        let mut joins = Vec::new();
        for (index, line) in lines.enumerate() {
            let error = || format!("invalid flow debug record at line {}", index + 3);
            let fields: Vec<_> = line.split(',').collect();
            let [kind, trace, other, u, v, h, q] = fields.as_slice() else {
                return Err(error());
            };
            let trace: usize = trace.parse().map_err(|_| error())?;
            let other: usize = other.parse().map_err(|_| error())?;
            let u: f64 = u.parse().map_err(|_| error())?;
            let v: f64 = v.parse().map_err(|_| error())?;
            let h: f64 = h.parse().map_err(|_| error())?;
            let q: f64 = q.parse().map_err(|_| error())?;
            if !h.is_finite()
                || !q.is_finite()
                || q <= 0.0
                || !(0.0..=(lattice.columns() - 1) as f64).contains(&u)
                || !(0.0..=(lattice.rows() - 1) as f64).contains(&v)
                || trace == 0
            {
                return Err(error());
            }
            let point = DVec3::from_array(lattice.point(u, v).to_array()) * (radius + h);
            match *kind {
                "point" if other == 0 && trace <= paths.len() + 1 => {
                    if trace == paths.len() + 1 {
                        paths.push(Vec::new());
                    }
                    paths[trace - 1].push(point);
                }
                "join" if other > 0 && other < trace && trace <= paths.len() => {
                    joins.push((other, point, q));
                }
                "source" | "terminal" | "confluence" if other == 0 && trace <= paths.len() => {
                    let kind = match *kind {
                        "source" => MarkerKind::Source,
                        "terminal" => MarkerKind::Terminal,
                        _ => MarkerKind::Confluence,
                    };
                    markers.push(Marker {
                        kind,
                        trace,
                        point,
                        discharge: q,
                        incoming: Vec::new(),
                    });
                }
                _ => return Err(error()),
            }
        }
        if paths.is_empty() || paths.iter().any(Vec::is_empty) {
            return Err("flow debug data has no complete traces".into());
        }
        for marker in &mut markers {
            if marker.kind == MarkerKind::Confluence {
                marker.incoming = joins
                    .iter()
                    .filter(|(receiver, point, _)| {
                        *receiver == marker.trace && point.distance(marker.point) < 1e-5
                    })
                    .map(|(_, _, q)| *q)
                    .collect();
                if marker.incoming.is_empty() {
                    return Err("confluence is missing its incoming discharge".into());
                }
            }
        }
        // Keep endpoints and sample the display polyline at sub-metre
        // intervals. The complete integrator output remains in the CSV.
        for path in &mut paths {
            let last = *path.last().unwrap();
            let mut display = vec![path[0]];
            for &p in &path[1..] {
                if p.distance(*display.last().unwrap()) >= 0.25 {
                    display.push(p);
                }
            }
            if *display.last().unwrap() != last {
                display.push(last);
            }
            *path = display;
        }
        Ok(Some(Self {
            enabled,
            paths,
            markers,
        }))
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
struct FlowLines;

#[derive(Component)]
struct Legend;

#[derive(Component)]
struct MarkerLabel(usize);

pub(super) fn install(app: &mut App, debug: FlowDebug) {
    app.insert_resource(debug)
        .insert_gizmo_config(
            FlowLines,
            GizmoConfig {
                depth_bias: -1.0,
                line: GizmoLineConfig {
                    width: 2.5,
                    ..default()
                },
                ..default()
            },
        )
        .add_systems(PostStartup, legend)
        .add_systems(Update, toggle)
        .add_systems(
            PostUpdate,
            draw.after(bevy::transform::TransformSystems::Propagate),
        );
}

fn legend(
    mut commands: Commands,
    debug: Res<FlowDebug>,
    camera: Single<Entity, With<OceanPlanetCamera>>,
) {
    let count = |kind| debug.markers.iter().filter(|m| m.kind == kind).count();
    let total = |kind| {
        debug
            .markers
            .iter()
            .filter(|m| m.kind == kind)
            .map(|m| m.discharge)
            .sum::<f64>()
    };
    commands.spawn((
        Legend,
        Text::new(format!(
            "FLOW DEBUG   [F5]\n{} source paths | {} confluences | {} terminals\nInflow {:.2} {UNIT}   Terminal discharge {:.2} {UNIT}\nGreen ring: source   Red X: terminal\nYellow diamond: actual confluence\nColored arrows: downhill flow at the bed (x-ray)",
            debug.paths.len(), count(MarkerKind::Confluence), count(MarkerKind::Terminal),
            total(MarkerKind::Source), total(MarkerKind::Terminal)
        )),
        TextFont { font_size: FontSize::Px(16.0), ..default() },
        TextColor(Color::WHITE),
        bevy::ui::UiTargetCamera(*camera),
        BackgroundColor(Color::srgba(0.02, 0.025, 0.03, 0.86)),
        Node {
            position_type: PositionType::Absolute,
            top: px(12.0),
            left: px(12.0),
            padding: UiRect::all(px(12.0)),
            ..default()
        },
        if debug.enabled { Visibility::Visible } else { Visibility::Hidden },
    ));
    for (i, marker) in debug.markers.iter().enumerate() {
        commands.spawn((
            MarkerLabel(i),
            Text::new(marker.label()),
            TextFont {
                font_size: FontSize::Px(15.0),
                ..default()
            },
            TextColor(marker.color()),
            bevy::ui::UiTargetCamera(*camera),
            BackgroundColor(Color::srgba(0.02, 0.025, 0.03, 0.8)),
            Node {
                position_type: PositionType::Absolute,
                padding: UiRect::all(px(3.0)),
                ..default()
            },
            Visibility::Hidden,
        ));
    }
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut debug: ResMut<FlowDebug>,
    mut legend: Query<&mut Visibility, With<Legend>>,
) {
    if keys.just_pressed(KeyCode::F5) {
        debug.enabled = !debug.enabled;
        for mut visibility in &mut legend {
            *visibility = if debug.enabled {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
        }
    }
}

fn draw(
    debug: Res<FlowDebug>,
    camera: Query<(&OceanPlanetCamera, &Camera, &GlobalTransform)>,
    mut gizmos: Gizmos<FlowLines>,
    mut labels: Query<(&MarkerLabel, &mut Node, &mut Visibility)>,
) {
    let Ok((eye, camera, transform)) = camera.single() else {
        return;
    };
    let eye = eye.0;
    let relative = |p: DVec3| (p - eye).as_vec3();
    for (label, mut node, mut visibility) in &mut labels {
        *visibility = Visibility::Hidden;
        if !debug.enabled {
            continue;
        }
        let marker = &debug.markers[label.0];
        let Ok(p) = camera.world_to_viewport(transform, relative(marker.point)) else {
            continue;
        };
        let Some(size) = camera.logical_viewport_size() else {
            continue;
        };
        if p.x < 0.0 || p.y < 0.0 || p.x > size.x || p.y > size.y {
            continue;
        }
        node.left = px((p.x + 12.0).min(size.x - 110.0).max(0.0));
        node.top = px(if marker.kind == MarkerKind::Terminal {
            p.y + 8.0
        } else {
            (p.y - 27.0).max(0.0)
        });
        *visibility = Visibility::Visible;
    }
    if !debug.enabled {
        return;
    }
    let marker_size = |p: DVec3| (p.distance(eye) * 0.007).clamp(1.0, 10.0);
    let tangent_axes = |p: DVec3| {
        let radial = p.normalize();
        let east = DVec3::Y
            .cross(radial)
            .normalize_or(radial.any_orthonormal_vector());
        (east, radial.cross(east))
    };
    let palette = [
        Color::srgb(0.20, 0.95, 1.0),
        Color::srgb(1.0, 0.55, 0.98),
        Color::srgb(0.95, 0.95, 1.0),
        Color::srgb(0.56, 0.78, 1.0),
    ];
    for (index, path) in debug.paths.iter().enumerate() {
        let color = palette[index % palette.len()];
        let mut since_arrow = 20.0;
        for (i, w) in path.windows(2).enumerate() {
            gizmos.line(relative(w[0]), relative(w[1]), color);
            since_arrow += w[0].distance(w[1]);
            if since_arrow < 35.0 {
                continue;
            }
            since_arrow = 0.0;
            let p = w[1];
            let from = path[..=i]
                .iter()
                .rev()
                .find(|q| q.distance(p) >= 3.0)
                .copied()
                .unwrap_or(w[0]);
            let forward = (p - from).normalize_or_zero();
            let side = p.normalize().cross(forward).normalize_or_zero();
            let size = marker_size(p) * 0.8;
            let tail = p - forward * size;
            for sign in [-1.0, 1.0] {
                gizmos.line(
                    relative(p),
                    relative(tail + side * size * 0.55 * sign),
                    color,
                );
            }
        }
    }
    for marker in &debug.markers {
        let p = marker.point;
        let size = marker_size(p);
        let (east, north) = tangent_axes(p);
        let color = marker.color();
        match marker.kind {
            MarkerKind::Source => {
                let ring = |i: usize| {
                    let theta = i as f64 * std::f64::consts::TAU / 16.0;
                    p + size * (east * theta.cos() + north * theta.sin())
                };
                for i in 0..16 {
                    gizmos.line(relative(ring(i)), relative(ring(i + 1)), color);
                }
            }
            MarkerKind::Terminal => {
                for axis in [east + north, east - north] {
                    gizmos.line(relative(p - axis * size), relative(p + axis * size), color);
                }
            }
            MarkerKind::Confluence => {
                let size = size * 1.3;
                let points = [
                    p + east * size,
                    p + north * size,
                    p - east * size,
                    p - north * size,
                ];
                for i in 0..4 {
                    gizmos.line(relative(points[i]), relative(points[(i + 1) % 4]), color);
                }
            }
        }
    }
}
