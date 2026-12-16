//! Interactive 3D Sphere Topology visualizer for Hadron swarm.
//!
//! Projects quarks and their active execution/spawning topology onto a
//! mathematical 3D cosmic sphere using perspective projection, depth scaling,
//! neural constellation wireframe lattices, glowing singularity core,
//! traveling orbital photon belt, animated excitation halos, and dynamic delegation links.

use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::sync::LazyLock;
use super::*;
use gpui::{
    canvas, fill, point, px, quad, size, BorderStyle, Bounds, Hsla, MouseButton, PathBuilder,
    TextAlign, TextRun,
};
use crate::model::tasks::TaskState;

const SWARM_3D_HIT_RADIUS_PX: f32 = 24.0;
const MAX_SWARM_3D_LABELS: usize = 14;

/// 3D point in virtual sphere coordinate space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point3D {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Point3D {
    #[cfg(test)]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// Scale point coordinates by a scalar factor.
    #[inline(always)]
    pub fn scale(&self, factor: f32) -> Self {
        Self {
            x: self.x * factor,
            y: self.y * factor,
            z: self.z * factor,
        }
    }

    /// Spherical coordinates to Cartesian (radius, latitude theta [-pi/2, pi/2], longitude phi [0, 2pi]).
    pub fn from_spherical(radius: f32, theta: f32, phi: f32) -> Self {
        let cos_theta = theta.cos();
        Self {
            x: radius * cos_theta * phi.cos(),
            y: radius * theta.sin(),
            z: radius * cos_theta * phi.sin(),
        }
    }

    /// Rotate point around Y-axis (yaw) and X-axis (pitch).
    #[cfg(test)]
    pub fn rotate(&self, yaw: f32, pitch: f32) -> Self {
        let cos_y = yaw.cos();
        let sin_y = yaw.sin();
        let x1 = self.x * cos_y + self.z * sin_y;
        let y1 = self.y;
        let z1 = -self.x * sin_y + self.z * cos_y;

        let cos_p = pitch.cos();
        let sin_p = pitch.sin();
        let x2 = x1;
        let y2 = y1 * cos_p - z1 * sin_p;
        let z2 = y1 * sin_p + z1 * cos_p;

        Self { x: x2, y: y2, z: z2 }
    }

    /// Rotate point around Z-axis (roll / celestial inclination tilt).
    pub fn rotate_z(&self, angle: f32) -> Self {
        let cos_a = angle.cos();
        let sin_a = angle.sin();
        Self {
            x: self.x * cos_a - self.y * sin_a,
            y: self.x * sin_a + self.y * cos_a,
            z: self.z,
        }
    }

    /// Project 3D point to 2D screen coordinate with perspective depth scaling.
    #[inline(always)]
    pub fn project(&self, center_x: f32, center_y: f32, distance: f32) -> (f32, f32, f32, f32) {
        let depth_offset = distance + 220.0;
        let scale = (distance / (depth_offset - self.z)).clamp(0.35, 2.5);
        let screen_x = center_x + self.x * scale;
        let screen_y = center_y - self.y * scale; // Invert Y for screen coordinates
        (screen_x, screen_y, self.z, scale)
    }

    /// Squared Euclidean distance between two 3D points.
    #[inline(always)]
    pub fn dist_sq(&self, other: &Point3D) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let dz = self.z - other.z;
        dx * dx + dy * dy + dz * dz
    }
}

/// High-performance 3x3 rotation matrix for 3D sphere coordinate transformations.
///
/// Avoids calculating trigonometric functions (sin/cos) per point by computing the
/// composite Euler rotation matrix once per frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation3D {
    m00: f32, m01: f32, m02: f32,
    m10: f32, m11: f32, m12: f32,
    m20: f32, m21: f32, m22: f32,
}

impl Rotation3D {
    /// Compute 3D rotation matrix for yaw (Y-axis) and pitch (X-axis).
    pub fn new(yaw: f32, pitch: f32) -> Self {
        let cy = yaw.cos();
        let sy = yaw.sin();
        let cp = pitch.cos();
        let sp = pitch.sin();
        Self {
            m00: cy,        m01: 0.0, m02: sy,
            m10: sy * sp,   m11: cp,  m12: -cy * sp,
            m20: -sy * cp,  m21: sp,  m22: cy * cp,
        }
    }

    /// Transform a 3D point using this rotation matrix.
    #[inline(always)]
    pub fn transform(&self, p: Point3D) -> Point3D {
        Point3D {
            x: self.m00 * p.x + self.m01 * p.y + self.m02 * p.z,
            y: self.m10 * p.x + self.m11 * p.y + self.m12 * p.z,
            z: self.m20 * p.x + self.m21 * p.y + self.m22 * p.z,
        }
    }
}

// -----------------------------------------------------------------------------
// Precomputed Static Topology & Geometry Tables
// -----------------------------------------------------------------------------

struct StarSeed {
    unit_p: Point3D,
    star_dist_mult: f32,
    seed: f32,
    color_type: u8,
}

static STAR_FIELD: LazyLock<[StarSeed; 48]> = LazyLock::new(|| {
    std::array::from_fn(|s_ix| {
        let seed = s_ix as f32;
        let star_dist_mult = 1.35 + (seed * 0.027);
        let star_theta = ((seed * 1.618).sin() * 0.9).asin();
        let star_phi = seed * 2.39996323;
        let unit_p = Point3D::from_spherical(star_dist_mult, star_theta, star_phi);
        StarSeed {
            unit_p,
            star_dist_mult,
            seed,
            color_type: (s_ix % 3) as u8,
        }
    })
});

const LATTICE_COUNT: usize = 64;

static LATTICE_UNIT_NODES: LazyLock<[Point3D; LATTICE_COUNT]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let lat_frac = ((i as f32 + 0.5) / LATTICE_COUNT as f32) * 2.0 - 1.0;
        let theta = (lat_frac * 0.94).asin();
        let phi = i as f32 * 2.39996323;
        Point3D::from_spherical(1.0, theta, phi)
    })
});

static LATTICE_STATIC_EDGES: LazyLock<Vec<(usize, usize)>> = LazyLock::new(|| {
    let nodes = &*LATTICE_UNIT_NODES;
    let mut edges = Vec::with_capacity(160);
    let max_link_sq = 0.44 * 0.44;
    for i in 0..LATTICE_COUNT {
        for j in (i + 1)..LATTICE_COUNT {
            if nodes[i].dist_sq(&nodes[j]) < max_link_sq {
                edges.push((i, j));
            }
        }
    }
    edges
});

const LAT_STEPS: usize = 36;
const NUM_LATS: usize = 5;
const MERIDIAN_STEPS: usize = 36;
const NUM_MERIDIANS: usize = 8;
const BELT_STEPS: usize = 48;

static LATITUDE_UNIT_RINGS: LazyLock<[[Point3D; LAT_STEPS + 1]; NUM_LATS]> = LazyLock::new(|| {
    let lats = [-0.8f32, -0.4, 0.0, 0.4, 0.8];
    std::array::from_fn(|ring_idx| {
        let lat_theta = lats[ring_idx] * (PI * 0.42);
        std::array::from_fn(|step| {
            let phi = (step as f32 / LAT_STEPS as f32) * (2.0 * PI);
            Point3D::from_spherical(1.0, lat_theta, phi)
        })
    })
});

static LONGITUDE_UNIT_MERIDIANS: LazyLock<[[Point3D; MERIDIAN_STEPS + 1]; NUM_MERIDIANS]> = LazyLock::new(|| {
    std::array::from_fn(|m_idx| {
        let phi = (m_idx as f32 / NUM_MERIDIANS as f32) * (2.0 * PI);
        std::array::from_fn(|step| {
            let theta = (step as f32 / MERIDIAN_STEPS as f32) * PI - (PI / 2.0);
            Point3D::from_spherical(1.0, theta, phi)
        })
    })
});

static BELT_UNIT_RING: LazyLock<[Point3D; BELT_STEPS + 1]> = LazyLock::new(|| {
    let belt_tilt = 28.0 * (PI / 180.0);
    std::array::from_fn(|step| {
        let phi = (step as f32 / BELT_STEPS as f32) * (2.0 * PI);
        Point3D::from_spherical(1.18, 0.0, phi).rotate_z(belt_tilt)
    })
});

/// Resolve the phase-specific excitation halo color for a quark's live activity.
pub fn phase_halo_color(doing: Option<hadron_lattice::live::Doing>) -> Hsla {
    match doing {
        Some(hadron_lattice::live::Doing::Thinking) => theme::halo_reasoning(), // Warm Violet #A87FFB
        Some(hadron_lattice::live::Doing::Working) => theme::success().into(), // Emerald-Mint #62C073
        Some(hadron_lattice::live::Doing::Planning) => theme::halo_reasoning(),
        Some(hadron_lattice::live::Doing::Speaking) => theme::warning().into(), // Warm Amber #E5C07B
        Some(hadron_lattice::live::Doing::Gating) => theme::info().into(), // Muted Orchid #C778DD
        None => theme::success().into(),
    }
}

/// Compute (yaw, pitch) camera rotation angles to bring a node at spherical coordinates
/// (theta, phi) directly to the front-facing center of the view (x = 0, y = 0, z > 0).
pub fn focus_angles_for_spherical(theta: f32, phi: f32) -> (f32, f32) {
    let mut yaw = (phi - PI * 0.5) % (2.0 * PI);
    if yaw < 0.0 {
        yaw += 2.0 * PI;
    }
    let pitch = theta.clamp(-1.45, 1.45);
    (yaw, pitch)
}

/// Quick camera orbit presets for `Swarm 3D`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwarmCameraPreset {
    Iso,
    Top,
    FocusOrch,
}

/// Compute `(yaw, pitch)` angles for a `Swarm 3D` camera orbit preset.
pub(crate) fn swarm_camera_preset_angles(
    preset: SwarmCameraPreset,
    orch_spherical: Option<(f32, f32)>,
) -> (f32, f32) {
    match preset {
        SwarmCameraPreset::Iso => (0.62, 0.42),
        SwarmCameraPreset::Top => focus_angles_for_spherical(1.45, PI * 0.5),
        SwarmCameraPreset::FocusOrch => {
            let (th, ph) = orch_spherical.unwrap_or((1.12, 0.0));
            focus_angles_for_spherical(th, ph)
        }
    }
}

/// Partition roster quarks into inner-shell seated nodes and optional outer-shell catalogue nodes.
pub(crate) fn partition_swarm_roster<'a>(
    roster: &'a [RosterRow],
    show_catalogue: bool,
) -> (Vec<&'a RosterRow>, Vec<&'a RosterRow>) {
    let mut seated = Vec::new();
    let mut catalogue = Vec::new();
    for row in roster {
        if row.enabled && row.adopted {
            seated.push(row);
        } else if show_catalogue {
            catalogue.push(row);
        }
    }
    (seated, catalogue)
}

/// Theme-polarity-aware palette for the `Swarm 3D` canvas and `Dependencies` graph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SwarmCanvasPalette {
    pub is_dark: bool,
    pub star_primary: Hsla,
    pub star_secondary: Hsla,
    pub star_sparkle: Hsla,
    pub core_nebula: Hsla,
    pub core_corona: Hsla,
    pub core_inner: Hsla,
    pub core_center: Hsla,
    pub lattice_back: Hsla,
    pub lattice_front: Hsla,
    pub lattice_node_halo: Hsla,
    pub lattice_node_front: Hsla,
    pub lattice_node_back: Hsla,
    pub latitude_ring: Hsla,
    pub meridian_ring: Hsla,
    pub belt_ring: Hsla,
    pub photon_halo: Hsla,
    pub photon_core: Hsla,
    pub delegation_stream: Hsla,
    pub delegation_packet: Hsla,
    pub node_rim: Hsla,
    pub node_specular: Hsla,
    pub selection_reticle: Hsla,
    pub selection_reticle_ring: Hsla,
    pub hover_reticle: Hsla,
    pub label_bg: Hsla,
    pub label_bg_active: Hsla,
    pub label_border: Hsla,
    pub label_border_active: Hsla,
    pub label_text: Hsla,
    pub dep_edge_neutral: Hsla,
    pub dep_edge_selected: Hsla,
    pub dep_edge_modified: Hsla,
    pub dep_edge_impacted: Hsla,
    pub diagram_layers: [Hsla; 8],
}

impl SwarmCanvasPalette {
    pub(crate) fn for_theme() -> Self {
        let is_dark = theme::is_dark();
        let diagram = theme::diagram_palette();
        let diagram_layers = diagram.map(Hsla::from);
        if is_dark {
            Self {
                is_dark: true,
                star_primary: theme::accent().opacity(0.38).into(),
                star_secondary: theme::info().opacity(0.30).into(),
                star_sparkle: theme::text().opacity(0.45).into(),
                core_nebula: theme::bg_surface_raised().opacity(0.24).into(),
                core_corona: theme::accent().opacity(0.20).into(),
                core_inner: theme::info().opacity(0.34).into(),
                core_center: theme::text().opacity(0.70).into(),
                lattice_back: theme::accent().opacity(0.10).into(),
                lattice_front: theme::info().opacity(0.18).into(),
                lattice_node_halo: theme::accent().opacity(0.24).into(),
                lattice_node_front: theme::text().opacity(0.82).into(),
                lattice_node_back: theme::text_muted().opacity(0.30).into(),
                latitude_ring: theme::accent().opacity(0.13).into(),
                meridian_ring: theme::accent().opacity(0.11).into(),
                belt_ring: theme::info().opacity(0.22).into(),
                photon_halo: theme::accent().opacity(0.28).into(),
                photon_core: theme::text().opacity(0.92).into(),
                delegation_stream: theme::accent().opacity(0.60).into(),
                delegation_packet: theme::success().into(),
                node_rim: theme::canvas_base(),
                node_specular: theme::text().opacity(0.68).into(),
                selection_reticle: theme::info().opacity(0.24).into(),
                selection_reticle_ring: theme::accent().opacity(0.92).into(),
                hover_reticle: theme::info().opacity(0.84).into(),
                label_bg: theme::bg_elevated().opacity(0.90).into(),
                label_bg_active: theme::accent_soft().opacity(0.96).into(),
                label_border: theme::hairline_border(),
                label_border_active: theme::accent().opacity(0.85).into(),
                label_text: theme::text().into(),
                dep_edge_neutral: diagram[6].opacity(0.42).into(),
                dep_edge_selected: theme::accent().opacity(0.92).into(),
                dep_edge_modified: theme::warning().opacity(0.85).into(),
                dep_edge_impacted: theme::info().opacity(0.78).into(),
                diagram_layers,
            }
        } else {
            Self {
                is_dark: false,
                star_primary: theme::accent().opacity(0.42).into(),
                star_secondary: theme::info().opacity(0.38).into(),
                star_sparkle: diagram[5].opacity(0.46).into(),
                core_nebula: theme::accent().opacity(0.11).into(),
                core_corona: theme::accent().opacity(0.18).into(),
                core_inner: theme::info().opacity(0.30).into(),
                core_center: theme::bg_surface().opacity(0.92).into(),
                lattice_back: theme::accent().opacity(0.14).into(),
                lattice_front: theme::info().opacity(0.26).into(),
                lattice_node_halo: theme::info().opacity(0.28).into(),
                lattice_node_front: theme::accent().opacity(0.78).into(),
                lattice_node_back: theme::text_muted().opacity(0.32).into(),
                latitude_ring: theme::accent().opacity(0.22).into(),
                meridian_ring: theme::accent().opacity(0.18).into(),
                belt_ring: theme::info().opacity(0.32).into(),
                photon_halo: theme::accent().opacity(0.30).into(),
                photon_core: theme::info().opacity(0.92).into(),
                delegation_stream: theme::accent().opacity(0.72).into(),
                delegation_packet: theme::success().into(),
                node_rim: theme::canvas_base(),
                node_specular: theme::bg_surface().opacity(0.88).into(),
                selection_reticle: theme::accent().opacity(0.26).into(),
                selection_reticle_ring: theme::accent().opacity(0.95).into(),
                hover_reticle: theme::info().opacity(0.88).into(),
                label_bg: theme::bg_surface().opacity(0.94).into(),
                label_bg_active: theme::accent_soft().opacity(0.98).into(),
                label_border: theme::hairline_border(),
                label_border_active: theme::accent().opacity(0.90).into(),
                label_text: theme::text().into(),
                dep_edge_neutral: diagram[6].opacity(0.55).into(),
                dep_edge_selected: theme::accent().opacity(0.94).into(),
                dep_edge_modified: theme::warning().opacity(0.88).into(),
                dep_edge_impacted: theme::info().opacity(0.85).into(),
                diagram_layers,
            }
        }
    }

    pub(crate) fn layer_color(&self, layer_ix: usize) -> Hsla {
        self.diagram_layers[layer_ix % self.diagram_layers.len()]
    }
}

pub(crate) fn find_closest_hit_node(
    hit_nodes: &[(String, f32, f32)],
    x: f32,
    y: f32,
    max_radius_px: f32,
) -> Option<String> {
    let mut best: Option<String> = None;
    let mut min_dist_sq = max_radius_px * max_radius_px;
    // Iterate front-to-back (`hit_nodes` is depth-sorted back-to-front) so front nodes win ties.
    for (id, sx, sy) in hit_nodes.iter().rev() {
        let dx = *sx - x;
        let dy = *sy - y;
        let d_sq = dx * dx + dy * dy;
        if d_sq < min_dist_sq {
            min_dist_sq = d_sq;
            best = Some(id.clone());
        }
    }
    best
}

pub(crate) fn format_swarm_label_tag(name: &str, max_chars: usize) -> String {
    let clean = name.trim().trim_start_matches('@');
    let mut out = String::from("@");
    let mut count = 0usize;
    for ch in clean.chars() {
        if count >= max_chars {
            out.push('…');
            return out;
        }
        out.push(ch);
        count += 1;
    }
    out
}

pub(crate) fn bezier_delegation_arrowhead(
    from: (f32, f32),
    ctrl: (f32, f32),
    to: (f32, f32),
    target_radius: f32,
    scale: f32,
) -> Option<((f32, f32), (f32, f32), (f32, f32))> {
    let span_x = to.0 - from.0;
    let span_y = to.1 - from.1;
    if span_x * span_x + span_y * span_y < 64.0 {
        return None;
    }

    // Cubic bezier with P1 = P2 = ctrl:
    // B(t) = (1-t)^3 P0 + 3 t (1-t) ctrl + t^3 P3
    // B'(t) = 3 (1-t)^2 (ctrl - P0) + 3 t^2 (P3 - ctrl)
    let eval_pos = |t: f32| -> (f32, f32) {
        let inv = 1.0 - t;
        let a = inv * inv * inv;
        let b = 3.0 * t * inv;
        let c = t * t * t;
        (
            a * from.0 + b * ctrl.0 + c * to.0,
            a * from.1 + b * ctrl.1 + c * to.1,
        )
    };
    let eval_tangent = |t: f32| -> (f32, f32) {
        let inv = 1.0 - t;
        let a = 3.0 * inv * inv;
        let c = 3.0 * t * t;
        (
            a * (ctrl.0 - from.0) + c * (to.0 - ctrl.0),
            a * (ctrl.1 - from.1) + c * (to.1 - ctrl.1),
        )
    };

    let desired_clearance = target_radius + 4.5;
    let mut t_tip = 0.90f32;
    let mut step = 0.96f32;
    while step >= 0.52 {
        let p = eval_pos(step);
        let dx = to.0 - p.0;
        let dy = to.1 - p.1;
        if (dx * dx + dy * dy).sqrt() >= desired_clearance {
            t_tip = step;
            break;
        }
        step -= 0.03;
    }

    let tip = eval_pos(t_tip);
    let mut tan = eval_tangent(t_tip);
    let mut mag = (tan.0 * tan.0 + tan.1 * tan.1).sqrt();
    if mag < 1e-3 {
        tan = (to.0 - from.0, to.1 - from.1);
        mag = (tan.0 * tan.0 + tan.1 * tan.1).sqrt();
        if mag < 1e-3 {
            return None;
        }
    }

    let ux = tan.0 / mag;
    let uy = tan.1 / mag;
    let head_len = (7.5 * scale).clamp(5.5, 10.0);
    let wing_w = head_len * 0.55;
    let base_x = tip.0 - ux * head_len;
    let base_y = tip.1 - uy * head_len;
    let perp_x = -uy * wing_w;
    let perp_y = ux * wing_w;

    Some((
        (base_x + perp_x, base_y + perp_y),
        tip,
        (base_x - perp_x, base_y - perp_y),
    ))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SwarmLabelBox {
    pub z_depth: f32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub priority: bool,
}

impl SwarmLabelBox {
    fn overlaps_with_margin(&self, other: &Self, margin: f32) -> bool {
        !(self.x + self.w + margin <= other.x
            || other.x + other.w + margin <= self.x
            || self.y + self.h + margin <= other.y
            || other.y + other.h + margin <= self.y)
    }
}

pub(crate) fn select_non_overlapping_swarm_labels(
    candidates: &[SwarmLabelBox],
    max_labels: usize,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by(|&a, &b| {
        candidates[b]
            .priority
            .cmp(&candidates[a].priority)
            .then_with(|| {
                candidates[b]
                    .z_depth
                    .partial_cmp(&candidates[a].z_depth)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut accepted: Vec<usize> = Vec::with_capacity(max_labels.min(candidates.len()));
    for idx in order {
        let cand = &candidates[idx];
        if accepted.len() >= max_labels && !cand.priority {
            continue;
        }
        let collides = accepted
            .iter()
            .any(|&acc_idx| cand.overlaps_with_margin(&candidates[acc_idx], 4.0));
        if collides && !cand.priority {
            continue;
        }
        // Keep priority labels even if they overlap another lower-priority item (priority items are processed first),
        // only drop if two priority items collide so they don't stack unreadably.
        if collides && accepted.iter().any(|&acc_idx| candidates[acc_idx].priority && cand.overlaps_with_margin(&candidates[acc_idx], 2.0)) {
            continue;
        }
        accepted.push(idx);
    }

    // Paint back-to-front so front labels render above deeper ones.
    accepted.sort_by(|&a, &b| {
        candidates[a]
            .z_depth
            .partial_cmp(&candidates[b].z_depth)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    accepted
}

fn paint_swarm_reticle(
    window: &mut gpui::Window,
    center: gpui::Point<gpui::Pixels>,
    radius: gpui::Pixels,
    is_selected: bool,
    is_hovered: bool,
    depth_alpha: f32,
    palette: &SwarmCanvasPalette,
) {
    if !is_selected && !is_hovered {
        return;
    }

    let r_f = f32::from(radius);
    let cx_f = f32::from(center.x);
    let cy_f = f32::from(center.y);

    let ring_r = r_f + if is_selected { 6.0 } else { 5.0 };
    let ring_color = if is_selected {
        palette.selection_reticle_ring.opacity(depth_alpha)
    } else {
        palette.hover_reticle.opacity(depth_alpha)
    };
    let mut ring = PathBuilder::stroke(px(if is_selected { 1.5 } else { 1.25 }));
    let steps = 24usize;
    for k in 0..=steps {
        let theta = (k as f32 / steps as f32) * (2.0 * PI);
        let pt = point(px(cx_f + ring_r * theta.cos()), px(cy_f + ring_r * theta.sin()));
        if k == 0 {
            ring.move_to(pt);
        } else {
            ring.line_to(pt);
        }
    }
    if let Ok(path) = ring.build() {
        window.paint_path(path, ring_color);
    }

    // Crisp vector corner brackets
    let b_r = r_f + if is_selected { 9.5 } else { 8.0 };
    let arm = if is_selected {
        (b_r * 0.42).clamp(4.5, 8.0)
    } else {
        (b_r * 0.30).clamp(3.0, 5.0)
    };
    let mut brackets = PathBuilder::stroke(px(if is_selected { 1.75 } else { 1.25 }));
    for &(sx, sy) in &[(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let corner_x = cx_f + sx * b_r;
        let corner_y = cy_f + sy * b_r;
        brackets.move_to(point(px(corner_x - sx * arm), px(corner_y)));
        brackets.line_to(point(px(corner_x), px(corner_y)));
        brackets.line_to(point(px(corner_x), px(corner_y - sy * arm)));
    }
    if let Ok(path) = brackets.build() {
        window.paint_path(path, ring_color);
    }
}

pub(crate) fn swarm_3d_hover_hud_tag(node: &ProjectedQuarkNode) -> String {
    format_swarm_label_tag(&node.name, 18)
}

fn swarm_3d_hover_hud_chip(node: &ProjectedQuarkNode) -> gpui::Stateful<gpui::Div> {
    let (_, state_label) =
        phase_status_icon_and_label(node.is_excited, node.is_enabled, node.live_phase);
    let phase_color = phase_halo_color(node.live_phase);
    let label_tag = swarm_3d_hover_hud_tag(node);

    h_flex()
        .id("swarm-3d-hover-hud")
        .absolute()
        .top_3()
        .right_3()
        .max_w(gpui::relative(0.88))
        .min_w_0()
        .items_center()
        .gap_1p5()
        .px_2p5()
        .py_1()
        .rounded_md()
        .bg(theme::glass_card().opacity(0.94))
        .border_1()
        .border_color(if node.is_excited {
            phase_color.opacity(0.55)
        } else {
            theme::hairline_border()
        })
        .text_xs()
        .child(div().flex_shrink_0().size_2().rounded_full().bg(node.color))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::text())
                .child(label_tag),
        )
        .child(div().flex_shrink_0().text_color(theme::text_muted()).child("·"))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(if node.is_excited {
                    phase_color
                } else {
                    theme::text_secondary().into()
                })
                .child(state_label),
        )
        .when_some(
            node.live_detail
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string),
            |row, detail| {
                row.child(div().flex_shrink_0().text_color(theme::text_muted()).child("·"))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .max_w(px(180.0))
                            .text_color(theme::text_muted())
                            .child(detail),
                    )
            },
        )
}

pub(crate) const CRATES_DOCK_DEFAULT_HEIGHT: f32 = 84.0;
pub(crate) const CRATES_DOCK_MIN_HEIGHT: f32 = 48.0;
pub(crate) const CRATES_DOCK_MAX_HEIGHT: f32 = 260.0;

pub(crate) const CRATES_INSPECTOR_DEFAULT_HEIGHT: f32 = 180.0;
pub(crate) const CRATES_INSPECTOR_MIN_HEIGHT: f32 = 88.0;
pub(crate) const CRATES_INSPECTOR_MAX_HEIGHT: f32 = 340.0;

pub(crate) const FEATURES_DOCK_DEFAULT_HEIGHT: f32 = 84.0;
pub(crate) const FEATURES_DOCK_MIN_HEIGHT: f32 = 48.0;
pub(crate) const FEATURES_DOCK_MAX_HEIGHT: f32 = 260.0;

pub(crate) const FEATURES_INSPECTOR_DEFAULT_HEIGHT: f32 = 190.0;
pub(crate) const FEATURES_INSPECTOR_MIN_HEIGHT: f32 = 96.0;
pub(crate) const FEATURES_INSPECTOR_MAX_HEIGHT: f32 = 380.0;

pub(crate) const NUCLEUS_DOCK_DEFAULT_HEIGHT: f32 = 130.0;
pub(crate) const NUCLEUS_DOCK_MIN_HEIGHT: f32 = 70.0;
pub(crate) const NUCLEUS_DOCK_MAX_HEIGHT: f32 = 320.0;

pub(crate) const NUCLEUS_PREVIEW_DEFAULT_HEIGHT: f32 = 220.0;
pub(crate) const NUCLEUS_PREVIEW_MIN_HEIGHT: f32 = 100.0;
pub(crate) const NUCLEUS_PREVIEW_MAX_HEIGHT: f32 = 420.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VisualizerSplitSlot {
    CratesDock,
    CratesInspector,
    FeaturesDock,
    FeaturesInspector,
    NucleusDock,
    NucleusPreview,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct VisualizerSplitBounds {
    pub default_h: f32,
    pub min_h: f32,
    pub max_h: f32,
    /// `true` when the pane sits above the flex center (dragging down grows it);
    /// `false` when the pane sits below the flex center (dragging up grows it).
    pub grow_down: bool,
}

impl VisualizerSplitSlot {
    pub(crate) const fn bounds(self) -> VisualizerSplitBounds {
        match self {
            Self::CratesDock => VisualizerSplitBounds {
                default_h: CRATES_DOCK_DEFAULT_HEIGHT,
                min_h: CRATES_DOCK_MIN_HEIGHT,
                max_h: CRATES_DOCK_MAX_HEIGHT,
                grow_down: true,
            },
            Self::CratesInspector => VisualizerSplitBounds {
                default_h: CRATES_INSPECTOR_DEFAULT_HEIGHT,
                min_h: CRATES_INSPECTOR_MIN_HEIGHT,
                max_h: CRATES_INSPECTOR_MAX_HEIGHT,
                grow_down: false,
            },
            Self::FeaturesDock => VisualizerSplitBounds {
                default_h: FEATURES_DOCK_DEFAULT_HEIGHT,
                min_h: FEATURES_DOCK_MIN_HEIGHT,
                max_h: FEATURES_DOCK_MAX_HEIGHT,
                grow_down: true,
            },
            Self::FeaturesInspector => VisualizerSplitBounds {
                default_h: FEATURES_INSPECTOR_DEFAULT_HEIGHT,
                min_h: FEATURES_INSPECTOR_MIN_HEIGHT,
                max_h: FEATURES_INSPECTOR_MAX_HEIGHT,
                grow_down: false,
            },
            Self::NucleusDock => VisualizerSplitBounds {
                default_h: NUCLEUS_DOCK_DEFAULT_HEIGHT,
                min_h: NUCLEUS_DOCK_MIN_HEIGHT,
                max_h: NUCLEUS_DOCK_MAX_HEIGHT,
                grow_down: false,
            },
            Self::NucleusPreview => VisualizerSplitBounds {
                default_h: NUCLEUS_PREVIEW_DEFAULT_HEIGHT,
                min_h: NUCLEUS_PREVIEW_MIN_HEIGHT,
                max_h: NUCLEUS_PREVIEW_MAX_HEIGHT,
                grow_down: false,
            },
        }
    }
}

pub(crate) fn clamp_visualizer_split_height(slot: VisualizerSplitSlot, raw_height: f32) -> f32 {
    let b = slot.bounds();
    if !raw_height.is_finite() {
        return b.default_h;
    }
    raw_height.clamp(b.min_h, b.max_h)
}

pub(crate) fn compute_visualizer_split_drag_height(
    slot: VisualizerSplitSlot,
    start_h: f32,
    delta_y: f32,
) -> f32 {
    let b = slot.bounds();
    let target = if b.grow_down {
        start_h + delta_y
    } else {
        start_h - delta_y
    };
    clamp_visualizer_split_height(slot, target)
}

pub(crate) struct VisualizerVSplitPane {
    pub height: f32,
    pub element: gpui::AnyElement,
    pub splitter: Option<gpui::AnyElement>,
}

pub(crate) fn visualizer_v_split_layout(
    id: impl Into<gpui::ElementId>,
    top: Option<VisualizerVSplitPane>,
    center_min_h: f32,
    center: gpui::AnyElement,
    bottom: Vec<VisualizerVSplitPane>,
) -> gpui::Stateful<gpui::Div> {
    let mut col = v_flex().id(id).size_full().min_h_0().overflow_hidden();
    if let Some(pane) = top {
        col = col
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .h(px(pane.height))
                    .min_h_0()
                    .overflow_hidden()
                    .child(pane.element),
            )
            .children(pane.splitter);
    }
    col = col.child(
        v_flex()
            .flex_1()
            .w_full()
            .min_h(px(center_min_h))
            .overflow_hidden()
            .child(center),
    );
    for pane in bottom {
        col = col.children(pane.splitter).child(
            div()
                .flex_none()
                .w_full()
                .h(px(pane.height))
                .min_h_0()
                .overflow_hidden()
                .child(pane.element),
        );
    }
    col
}

#[cfg(test)]
pub(crate) fn crates_deps_resizable_body(
    dock: impl IntoElement,
    dock_height: f32,
    canvas_area: impl IntoElement,
    inspector: Option<(gpui::AnyElement, f32)>,
) -> gpui::Stateful<gpui::Div> {
    let static_splitter = || {
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w_full()
            .h(px(5.0))
            .child(div().w_full().h(px(1.0)).bg(theme::hairline_border()))
            .into_any_element()
    };
    let top = VisualizerVSplitPane {
        height: clamp_visualizer_split_height(VisualizerSplitSlot::CratesDock, dock_height),
        element: dock.into_any_element(),
        splitter: Some(static_splitter()),
    };
    let bottom = inspector
        .into_iter()
        .map(|(el, h)| VisualizerVSplitPane {
            height: clamp_visualizer_split_height(VisualizerSplitSlot::CratesInspector, h),
            element: el,
            splitter: Some(static_splitter()),
        })
        .collect();
    visualizer_v_split_layout(
        "crates-deps-v-split",
        Some(top),
        140.0,
        canvas_area.into_any_element(),
        bottom,
    )
}

pub(crate) fn visualizer_mode_tooltip(mode: VisualizerMode) -> &'static str {
    match mode {
        VisualizerMode::Swarm3D => "Interactive 3D topology of seated and catalogue quarks",
        VisualizerMode::CratesAndModules => {
            "Workspace crate dependency layers and intra-crate module drill-down"
        }
        VisualizerMode::Features => {
            "Workspace feature architecture map, shared crates, entrypoints, and blast radius"
        }
        VisualizerMode::NucleusGraph => "Knowledge graph of Nucleus lessons, orphans, and links",
    }
}

pub(crate) fn phase_status_icon_and_label(
    is_excited: bool,
    is_enabled: bool,
    live_phase: Option<hadron_lattice::live::Doing>,
) -> (Option<IconName>, &'static str) {
    if is_excited {
        match live_phase {
            Some(hadron_lattice::live::Doing::Thinking) => {
                (Some(IconName::Bot), "Thinking (Reasoning)")
            }
            Some(hadron_lattice::live::Doing::Working) => {
                (Some(IconName::Cpu), "Working (Tool Execution)")
            }
            Some(hadron_lattice::live::Doing::Planning) => {
                (Some(IconName::Folder), "Planning (Task Breakdown)")
            }
            Some(hadron_lattice::live::Doing::Speaking) => {
                (Some(IconName::Bot), "Speaking (Field Reply)")
            }
            Some(hadron_lattice::live::Doing::Gating) => {
                (Some(IconName::CircleCheck), "Gating (Merge Gate / Checks)")
            }
            None => (Some(IconName::Asterisk), "Excited (Active Turn / Task)"),
        }
    } else if is_enabled {
        (None, "Idle · Ready")
    } else {
        (None, "Catalogue · Inactive")
    }
}

pub(crate) fn quark_chip_tooltip(
    name: &str,
    id: &str,
    model: &str,
    phase: Option<hadron_lattice::live::Doing>,
    detail: Option<&str>,
) -> String {
    let phase_str = match phase {
        Some(p) => p.label(),
        None => "Idle",
    };
    match detail.filter(|d| !d.trim().is_empty()) {
        Some(d) => format!("{name} (@{id}) · {model} · {phase_str}: {d}"),
        None => format!("{name} (@{id}) · {model} · {phase_str}"),
    }
}

pub(crate) fn sorted_crate_names(crate_positions: &HashMap<String, (f32, f32)>) -> Vec<String> {
    let mut names: Vec<String> = crate_positions.keys().cloned().collect();
    names.sort();
    names
}

pub(crate) fn filter_crate_names(
    all_crates: &[String],
    query: &str,
    only_modified: bool,
    direct: &HashSet<String>,
    impacted: &HashSet<String>,
) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    all_crates
        .iter()
        .filter(|name| {
            let matches_query = needle.is_empty() || name.to_lowercase().contains(&needle);
            let matches_mod =
                !only_modified || direct.contains(*name) || impacted.contains(*name);
            matches_query && matches_mod
        })
        .cloned()
        .collect()
}

pub(crate) fn crate_copy_path_payload(crate_name: &str, rel_dir: &str) -> Option<(String, String)> {
    let trimmed = rel_dir.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some((
        trimmed.to_string(),
        format!("Copied path for {crate_name}: {trimmed}"),
    ))
}

pub(crate) fn sorted_crate_edges(
    edges: &[hadron_forge::topology::TopologyEdge],
    crate_name: &str,
) -> (Vec<String>, Vec<String>) {
    let mut deps: Vec<String> = edges
        .iter()
        .filter(|e| e.relation == "depends_on" && e.source_id == crate_name)
        .map(|e| e.target_id.clone())
        .collect();
    deps.sort();
    deps.dedup();

    let mut dependents: Vec<String> = edges
        .iter()
        .filter(|e| e.relation == "depends_on" && e.target_id == crate_name)
        .map(|e| e.source_id.clone())
        .collect();
    dependents.sort();
    dependents.dedup();

    (deps, dependents)
}

pub(crate) fn crate_node_card_width(inspector_width: f32) -> f32 {
    if inspector_width <= 0.0 {
        168.0
    } else {
        (inspector_width * 0.28).clamp(112.0, 168.0)
    }
}

pub(crate) fn crate_tooltip_text(
    name: &str,
    layer_ix: usize,
    dep_count: usize,
    rdep_count: usize,
    is_direct: bool,
    is_impacted: bool,
) -> String {
    let status = if is_direct {
        " · Direct Modified"
    } else if is_impacted {
        " · Downstream Impacted"
    } else {
        ""
    };
    format!("{name} · Layer L{layer_ix} · {dep_count} deps · {rdep_count} rdeps{status}")
}

fn swarm_3d_header_bar(
    mode_switcher: impl IntoElement,
    hud_summary: impl IntoElement,
    hud_controls: impl IntoElement,
) -> gpui::Div {
    h_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex_wrap()
        .gap_2()
        .justify_between()
        .items_center()
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(theme::hairline_border())
        .child(mode_switcher)
        .child(hud_summary)
        .child(hud_controls)
}

fn swarm_3d_legend_pill() -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id("swarm-3d-legend")
        .absolute()
        .left_3()
        .bottom_3()
        .max_w(gpui::relative(0.92))
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .rounded_md()
        .bg(theme::glass_card().opacity(0.88))
        .border_1()
        .border_color(theme::hairline_border())
        .text_xs()
        .text_color(theme::text_muted())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(div().size_2().rounded_full().bg(theme::accent()))
                .child("Inner 1.0x Seated"),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .size_2()
                        .rounded_full()
                        .bg(theme::text_muted().opacity(0.55)),
                )
                .child("Outer 1.28x Catalogue"),
        )
        .child(div().child("Drag orbit · Scroll zoom"))
}

fn crate_inspector_links_row(
    deps_chips: Vec<gpui::AnyElement>,
    dependents_chips: Vec<gpui::AnyElement>,
) -> gpui::Div {
    let deps_empty = deps_chips.is_empty();
    let dependents_empty = dependents_chips.is_empty();

    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1p5()
        .items_center()
        .text_xs()
        .child(
            h_flex()
                .min_w_0()
                .max_w_full()
                .flex_wrap()
                .gap_1p5()
                .items_center()
                .child(div().flex_shrink_0().text_color(theme::text_muted()).child("Dependencies:"))
                .children(deps_chips)
                .when(deps_empty, |row| {
                    row.child(div().text_color(theme::text_muted()).child("None"))
                }),
        )
        .child(
            h_flex()
                .min_w_0()
                .max_w_full()
                .flex_wrap()
                .gap_1p5()
                .items_center()
                .child(div().flex_shrink_0().text_color(theme::text_muted()).child("Dependents:"))
                .children(dependents_chips)
                .when(dependents_empty, |row| {
                    row.child(div().text_color(theme::text_muted()).child("None"))
                }),
        )
}

/// A projected node ready for depth-sorted rendering and click hit-testing.
#[derive(Debug, Clone)]
pub struct ProjectedQuarkNode {
    pub id: String,
    pub name: String,
    pub model: String,
    pub color: Hsla,
    pub is_orchestrator: bool,
    pub is_enabled: bool,
    pub is_excited: bool,
    pub live_phase: Option<hadron_lattice::live::Doing>,
    pub live_detail: Option<String>,
    pub task_title: Option<String>,
    pub elapsed_secs: Option<u64>,
    pub tokens: u64,
    pub is_seated: bool,
    pub theta: f32,
    pub phi: f32,
    pub point_3d: Point3D,
    pub screen_x: f32,
    pub screen_y: f32,
    pub z_depth: f32,
    pub scale: f32,
    pub radius: f32,
}

pub(crate) fn should_pump_visualizer(
    workspace_mode: WorkspaceMode,
    inspector_collapsed: bool,
    right_rail_tab: RightRailTab,
    visualizer_mode: VisualizerMode,
) -> bool {
    workspace_mode != WorkspaceMode::Selector
        && !inspector_collapsed
        && right_rail_tab == RightRailTab::Visualizer
        && visualizer_mode == VisualizerMode::Swarm3D
}

pub(crate) fn step_visualizer_animation(
    yaw: &mut f32,
    anim_secs: &mut f32,
    auto_spin: bool,
    has_excited_nodes: bool,
    dt: f32,
) -> bool {
    if auto_spin {
        *yaw = (*yaw + dt * 0.28) % (2.0 * PI);
        *anim_secs = (*anim_secs + dt) % 1000.0;
        true
    } else if has_excited_nodes {
        *anim_secs = (*anim_secs + dt) % 1000.0;
        true
    } else {
        false
    }
}

impl super::Chamber {
    pub(super) fn visualizer_split_height(&self, slot: VisualizerSplitSlot) -> f32 {
        let raw = match slot {
            VisualizerSplitSlot::CratesDock => self.visualizer_crates_dock_height,
            VisualizerSplitSlot::CratesInspector => self.visualizer_crates_inspector_height,
            VisualizerSplitSlot::FeaturesDock => self.visualizer_features_dock_height,
            VisualizerSplitSlot::FeaturesInspector => self.visualizer_features_inspector_height,
            VisualizerSplitSlot::NucleusDock => self.visualizer_nucleus_dock_height,
            VisualizerSplitSlot::NucleusPreview => self.visualizer_nucleus_preview_height,
        };
        clamp_visualizer_split_height(slot, raw)
    }

    pub(super) fn set_visualizer_split_height(&mut self, slot: VisualizerSplitSlot, height: f32) {
        let clamped = clamp_visualizer_split_height(slot, height);
        match slot {
            VisualizerSplitSlot::CratesDock => self.visualizer_crates_dock_height = clamped,
            VisualizerSplitSlot::CratesInspector => {
                self.visualizer_crates_inspector_height = clamped;
            }
            VisualizerSplitSlot::FeaturesDock => self.visualizer_features_dock_height = clamped,
            VisualizerSplitSlot::FeaturesInspector => {
                self.visualizer_features_inspector_height = clamped;
            }
            VisualizerSplitSlot::NucleusDock => self.visualizer_nucleus_dock_height = clamped,
            VisualizerSplitSlot::NucleusPreview => self.visualizer_nucleus_preview_height = clamped,
        }
    }

    fn visualizer_v_splitter(
        &self,
        id: &'static str,
        slot: VisualizerSplitSlot,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let current_h = self.visualizer_split_height(slot);
        let is_dragging = self
            .visualizer_split_drag
            .is_some_and(|(active_slot, _, _)| active_slot == slot);
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w_full()
            .h(px(5.0))
            .cursor_row_resize()
            .bg(gpui::transparent_black())
            .hover(|s| s.bg(theme::accent().opacity(0.14)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _window, cx| {
                    this.visualizer_split_drag = Some((slot, f32::from(ev.position.y), current_h));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(1.0))
                    .bg(if is_dragging {
                        theme::accent().opacity(0.75).into()
                    } else {
                        theme::hairline_border()
                    }),
            )
            .into_any_element()
    }

    pub(super) fn visualizer_v_split(
        &self,
        id: &'static str,
        top: Option<(&'static str, VisualizerSplitSlot, gpui::AnyElement)>,
        center_min_h: f32,
        center: gpui::AnyElement,
        bottom: Vec<(&'static str, VisualizerSplitSlot, gpui::AnyElement)>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let top_pane = top.map(|(splitter_id, slot, element)| VisualizerVSplitPane {
            height: self.visualizer_split_height(slot),
            element,
            splitter: Some(self.visualizer_v_splitter(splitter_id, slot, cx)),
        });
        let bottom_panes = bottom
            .into_iter()
            .map(|(splitter_id, slot, element)| VisualizerVSplitPane {
                height: self.visualizer_split_height(slot),
                element,
                splitter: Some(self.visualizer_v_splitter(splitter_id, slot, cx)),
            })
            .collect();

        visualizer_v_split_layout(id, top_pane, center_min_h, center, bottom_panes)
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _window, cx| {
                let Some((slot, start_y, start_h)) = this.visualizer_split_drag else {
                    return;
                };
                if ev.pressed_button == Some(MouseButton::Left) {
                    let dy = f32::from(ev.position.y) - start_y;
                    let next_h = compute_visualizer_split_drag_height(slot, start_h, dy);
                    this.set_visualizer_split_height(slot, next_h);
                    cx.notify();
                } else {
                    this.visualizer_split_drag = None;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &gpui::MouseUpEvent, _window, cx| {
                    if this.visualizer_split_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _ev: &gpui::MouseUpEvent, _window, cx| {
                    if this.visualizer_split_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
    }

    pub(crate) fn has_excited_visualizer_nodes(&self) -> bool {
        self.view.roster.iter().any(|row| {
            let activity = self
                .last_live_activities
                .get(&row.id)
                .and_then(|a| a.as_ref());
            let has_active_task = self.view.tasks.iter().any(|t| {
                (t.to == row.id || t.from == row.id) && t.state == TaskState::Working
            });
            activity.is_some() || has_active_task
        })
    }

    pub(crate) fn pump_visualizer(&mut self, cx: &mut Context<Self>) {
        if !should_pump_visualizer(
            self.workspace_mode,
            self.prefs.inspector_collapsed,
            self.right_rail_tab,
            self.visualizer_mode,
        ) {
            self.visualizer_last_tick = None;
            return;
        }
        let now = std::time::Instant::now();
        let dt = self
            .visualizer_last_tick
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32().min(0.25))
            .unwrap_or(0.1);
        self.visualizer_last_tick = Some(now);

        let excited = self.has_excited_visualizer_nodes();
        if step_visualizer_animation(
            &mut self.visualizer_yaw,
            &mut self.visualizer_anim_secs,
            self.visualizer_auto_spin,
            excited,
            dt,
        ) {
            cx.notify();
        }
    }

    /// Render the interactive 3D Cosmic Sphere Topology visualizer view.
    pub(super) fn swarm_3d_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = chrono::Utc::now();
        let time_secs = self.visualizer_anim_secs;

        let yaw = self.visualizer_yaw;
        let pitch = self.visualizer_pitch;

        // Precompute rotation matrices for the frame
        let rot = Rotation3D::new(yaw, pitch);

        let roster = &self.view.roster;

        // Calculate active and excited counts accurately:
        // A quark is excited ONLY if it currently has fresh activity (thinking/working/planning/speaking)
        // OR an in-flight working task (TaskState::Working). Completed/Done tasks do NOT excite.
        let mut excited_quark_ids = std::collections::HashSet::new();
        for row in roster.iter() {
            let activity = self.last_live_activities.get(&row.id).and_then(|a| a.as_ref());
            let has_active_task = self.view.tasks.iter().any(|t| {
                (t.to == row.id || t.from == row.id) && t.state == TaskState::Working
            });

            if activity.is_some() || has_active_task {
                excited_quark_ids.insert(row.id.clone());
            }
        }

        // Active swarm links only for in-flight tasks
        let active_tasks: Vec<(String, String)> = self
            .view
            .tasks
            .iter()
            .filter(|t| t.state == TaskState::Working)
            .map(|t| (t.from.clone(), t.to.clone()))
            .collect();

        // Base sphere geometry (dynamic larger cosmic sphere scale)
        let zoom = self.visualizer_zoom.clamp(0.5, 3.0);
        let base_radius = 160.0 * zoom;

        // Ingest rich live activity capsules and active tasks
        let rich_capsules = crate::app::widgets::active_quarks_rich_with_tasks(
            roster,
            &self.view.tasks,
            |id| self.last_live_activities.get(id).and_then(|a| a.clone()),
            now,
        );
        let mut rich_by_id = std::collections::HashMap::new();
        for cap in rich_capsules {
            rich_by_id.insert(cap.quark_id.clone(), cap);
        }

        let active_task_for_row = |row_id: &str| -> Option<String> {
            self.view.tasks.iter().find(|t| (t.to == row_id || t.from == row_id) && t.state == TaskState::Working).map(|t| t.title.clone())
        };

        // Dual-shell spherical distribution:
        // Inner shell (1.0 * base_radius): seated, active swarm quarks
        // Outer shell (1.28 * base_radius): catalogue / unadopted quarks (when enabled)
        let show_catalogue = self.visualizer_show_catalogue;
        let (seated_quarks, catalogue_quarks) = partition_swarm_roster(roster, show_catalogue);

        let seated_has_orch = seated_quarks.iter().any(|r| matches!(r.flavor, Some(hadron_lattice::Flavor::Orchestrator)));
        let non_orch_seated_count = seated_quarks.len().saturating_sub(if seated_has_orch { 1 } else { 0 }).max(1);
        let cat_count = catalogue_quarks.len().max(1);

        let mut nodes: Vec<ProjectedQuarkNode> =
            Vec::with_capacity(seated_quarks.len() + catalogue_quarks.len());
        let mut seated_worker_idx = 0;

        for row in seated_quarks.iter() {
            let is_orchestrator = matches!(row.flavor, Some(hadron_lattice::Flavor::Orchestrator));
            let color = self.color_for(&row.id);
            let resolved = self.resolve_identity(&row.id);
            let is_excited = excited_quark_ids.contains(&row.id);
            let cap_opt = rich_by_id.get(&row.id);
            let live_phase = cap_opt.map(|c| c.doing);
            let live_detail = cap_opt.map(|c| c.detail.clone());
            let elapsed_secs = cap_opt.and_then(|c| c.elapsed_secs);
            let task_title = active_task_for_row(&row.id);

            let (theta, phi) = if is_orchestrator {
                (1.12f32, 0.0f32)
            } else {
                let lat_frac = ((seated_worker_idx as f32 + 0.5) / non_orch_seated_count as f32) * 2.0 - 1.0;
                let th = (lat_frac * 0.75).asin();
                let ph = seated_worker_idx as f32 * 2.39996323;
                seated_worker_idx += 1;
                (th, ph)
            };

            let p3d = Point3D::from_spherical(base_radius * 1.0, theta, phi);
            let rotated = rot.transform(p3d);

            nodes.push(ProjectedQuarkNode {
                id: row.id.clone(),
                name: resolved.name,
                model: if row.model.is_empty() { "default".into() } else { row.model.clone() },
                color,
                is_orchestrator,
                is_enabled: true,
                is_excited,
                live_phase,
                live_detail,
                task_title,
                elapsed_secs,
                tokens: row.tokens as u64,
                is_seated: true,
                theta,
                phi,
                point_3d: rotated,
                screen_x: 0.0,
                screen_y: 0.0,
                z_depth: rotated.z,
                scale: 1.0,
                radius: if is_orchestrator { 9.5 } else { 7.0 },
            });
        }

        for (c_idx, row) in catalogue_quarks.iter().enumerate() {
            let is_orchestrator = matches!(row.flavor, Some(hadron_lattice::Flavor::Orchestrator));
            let color = self.color_for(&row.id);
            let resolved = self.resolve_identity(&row.id);
            let is_excited = excited_quark_ids.contains(&row.id);
            let cap_opt = rich_by_id.get(&row.id);
            let live_phase = cap_opt.map(|c| c.doing);
            let live_detail = cap_opt.map(|c| c.detail.clone());
            let elapsed_secs = cap_opt.and_then(|c| c.elapsed_secs);
            let task_title = active_task_for_row(&row.id);

            let lat_frac = ((c_idx as f32 + 0.5) / cat_count as f32) * 2.0 - 1.0;
            let theta = (lat_frac * 0.85).asin();
            let phi = c_idx as f32 * 2.39996323 + 1.25;

            let p3d = Point3D::from_spherical(base_radius * 1.28, theta, phi);
            let rotated = rot.transform(p3d);

            nodes.push(ProjectedQuarkNode {
                id: row.id.clone(),
                name: resolved.name,
                model: if row.model.is_empty() { "default".into() } else { row.model.clone() },
                color,
                is_orchestrator,
                is_enabled: row.enabled && row.adopted,
                is_excited,
                live_phase,
                live_detail,
                task_title,
                elapsed_secs,
                tokens: row.tokens as u64,
                is_seated: false,
                theta,
                phi,
                point_3d: rotated,
                screen_x: 0.0,
                screen_y: 0.0,
                z_depth: rotated.z,
                scale: 1.0,
                radius: 5.5,
            });
        }

        let selected_quark = self.visualizer_selected_quark.clone();
        let hovered_quark = self.visualizer_hovered_quark.clone();
        let auto_spin = self.visualizer_auto_spin;
        let active_count = seated_quarks.len();
        let excited_count = excited_quark_ids.len();
        let orch_spherical = nodes.iter().find(|n| n.is_orchestrator).map(|n| (n.theta, n.phi));
        let palette = SwarmCanvasPalette::for_theme();

        // Top Status HUD with unambiguous stats and state chips
        let hud_summary = h_flex()
            .flex_wrap()
            .min_w_0()
            .max_w_full()
            .gap_2()
            .items_center()
            .child(
                div()
                    .id("vis-seated-summary")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::accent())
                    .tooltip(|window, cx| {
                        Tooltip::new("Seated quarks adopted in this workspace").build(window, cx)
                    })
                    .child(format!("{active_count} Seated")),
            )
            .child(
                if excited_count > 0 {
                    div()
                        .id("vis-excited-summary")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::success().opacity(0.18))
                        .border_1()
                        .border_color(theme::success().opacity(0.45))
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::success())
                        .tooltip(|window, cx| {
                            Tooltip::new("Quarks currently thinking, working, or gating")
                                .build(window, cx)
                        })
                        .child(
                            div()
                                .size_2()
                                .rounded_full()
                                .bg(theme::success()),
                        )
                        .child(format!("{excited_count} Excited"))
                } else {
                    div()
                        .id("vis-idle-summary")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .tooltip(|window, cx| {
                            Tooltip::new("All seated quarks are currently idle").build(window, cx)
                        })
                        .child(
                            div()
                                .size_2()
                                .rounded_full()
                                .bg(theme::info().opacity(0.45)),
                        )
                        .child("All Quarks Idle")
                },
            );

        // HUD Controls (Catalogue Filter, Camera Presets, Auto-Spin, Reset, Zoom In/Out)
        let (iso_yaw, iso_pitch) = swarm_camera_preset_angles(SwarmCameraPreset::Iso, orch_spherical);
        let (top_yaw, top_pitch) = swarm_camera_preset_angles(SwarmCameraPreset::Top, orch_spherical);
        let (orch_yaw, orch_pitch) =
            swarm_camera_preset_angles(SwarmCameraPreset::FocusOrch, orch_spherical);

        let hud_controls = h_flex()
            .flex_wrap()
            .min_w_0()
            .max_w_full()
            .gap_1p5()
            .items_center()
            .child(
                widgets::filter_pill("vis-toggle-catalogue", show_catalogue)
                    .tooltip(move |window, cx| {
                        let tip = if show_catalogue {
                            "Hide unadopted catalogue quarks on outer 1.28x shell"
                        } else {
                            "Show unadopted catalogue quarks on outer 1.28x shell"
                        };
                        Tooltip::new(tip).build(window, cx)
                    })
                    .child("Catalogue")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_show_catalogue = !this.visualizer_show_catalogue;
                        this.visualizer_hovered_quark = None;
                        if !this.visualizer_show_catalogue {
                            if let Some(sel) = this.visualizer_selected_quark.as_deref() {
                                let is_seated = this
                                    .view
                                    .roster
                                    .iter()
                                    .any(|r| r.id == sel && r.enabled && r.adopted);
                                if !is_seated {
                                    this.visualizer_selected_quark = None;
                                }
                            }
                        }
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("vis-preset-iso")
                    .tooltip(|window, cx| Tooltip::new("Isometric 3/4 orbit angle").build(window, cx))
                    .child("Iso")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_yaw = iso_yaw;
                        this.visualizer_pitch = iso_pitch;
                        this.visualizer_auto_spin = false;
                        this.visualizer_last_mouse = None;
                        this.visualizer_drag_moved = false;
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("vis-preset-top")
                    .tooltip(|window, cx| Tooltip::new("Top-down polar orbit angle").build(window, cx))
                    .child("Top")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_yaw = top_yaw;
                        this.visualizer_pitch = top_pitch;
                        this.visualizer_auto_spin = false;
                        this.visualizer_last_mouse = None;
                        this.visualizer_drag_moved = false;
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("vis-preset-orch")
                    .tooltip(|window, cx| {
                        Tooltip::new("Focus camera on the orchestrator node").build(window, cx)
                    })
                    .child("Focus Orch")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_yaw = orch_yaw;
                        this.visualizer_pitch = orch_pitch;
                        this.visualizer_auto_spin = false;
                        this.visualizer_last_mouse = None;
                        this.visualizer_drag_moved = false;
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("vis-zoom-out")
                    .tooltip(|window, cx| Tooltip::new("Zoom out (scroll down)").build(window, cx))
                    .child(Icon::new(IconName::Minus).xsmall())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_zoom = (this.visualizer_zoom - 0.15).clamp(0.5, 3.0);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(format!("{:.0}%", zoom * 100.0)),
            )
            .child(
                widgets::chip_button("vis-zoom-in")
                    .tooltip(|window, cx| Tooltip::new("Zoom in (scroll up)").build(window, cx))
                    .child(Icon::new(IconName::Plus).xsmall())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_zoom = (this.visualizer_zoom + 0.15).clamp(0.5, 3.0);
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("vis-toggle-spin")
                    .when(auto_spin, |btn| {
                        btn.bg(theme::accent_soft())
                            .border_color(theme::accent().opacity(0.55))
                            .text_color(theme::accent())
                    })
                    .tooltip(move |window, cx| {
                        let tip = if auto_spin {
                            "Pause automatic sphere rotation"
                        } else {
                            "Resume automatic sphere rotation"
                        };
                        Tooltip::new(tip).build(window, cx)
                    })
                    .child(
                        Icon::new(if auto_spin {
                            IconName::Pause
                        } else {
                            IconName::Play
                        })
                        .xsmall(),
                    )
                    .child(if auto_spin { "Auto-Spin: ON" } else { "Auto-Spin: OFF" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_auto_spin = !this.visualizer_auto_spin;
                        this.visualizer_last_tick = Some(std::time::Instant::now());
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("vis-reset-cam")
                    .tooltip(|window, cx| {
                        Tooltip::new("Reset camera orbit, zoom, and selection").build(window, cx)
                    })
                    .child(Icon::new(IconName::Redo).xsmall())
                    .child("Reset View")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_yaw = 0.0;
                        this.visualizer_pitch = 0.25;
                        this.visualizer_zoom = 1.0;
                        this.visualizer_auto_spin = true;
                        this.visualizer_selected_quark = None;
                        this.visualizer_hovered_quark = None;
                        this.visualizer_last_mouse = None;
                        this.visualizer_drag_moved = false;
                        cx.notify();
                    })),
            );

        let mode_switcher = self.visualizer_mode_switcher_header(cx);

        // Header strip
        let header = swarm_3d_header_bar(mode_switcher, hud_summary, hud_controls);

        // Interactive Live Swarm Activity & Seated Quarks Dock
        let seated_nodes: Vec<ProjectedQuarkNode> = nodes.iter().filter(|n| n.is_seated).cloned().collect();
        let current_selected = selected_quark.clone();
        let activity_dock = if seated_nodes.is_empty() {
            None
        } else {
            Some(
                h_flex()
                    .id("vis-activity-dock")
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .flex_wrap()
                    .px_3()
                    .py_2()
                    .gap_1p5()
                    .border_b_1()
                    .border_color(theme::hairline_border())
                    .bg(theme::glass_card().opacity(0.40))
                    .children(seated_nodes.iter().map(|node| {
                        let qid = node.id.clone();
                        let th = node.theta;
                        let ph = node.phi;
                        let is_sel = current_selected.as_deref() == Some(&node.id);
                        let p_color: Hsla = phase_halo_color(node.live_phase);
                        let p_rgba: gpui::Rgba = p_color.into();

                        let chip_bg: Hsla = if is_sel {
                            theme::accent_soft().into()
                        } else if node.is_excited {
                            p_rgba.opacity(0.14).into()
                        } else {
                            theme::bg_elevated().into()
                        };

                        let chip_border: Hsla = if is_sel {
                            theme::accent().into()
                        } else if node.is_excited {
                            p_rgba.opacity(0.40).into()
                        } else {
                            theme::hairline_border()
                        };

                        let chip_tip = quark_chip_tooltip(
                            &node.name,
                            &node.id,
                            &node.model,
                            node.live_phase,
                            node.live_detail.as_deref(),
                        );

                        h_flex()
                            .id(SharedString::from(format!("vis-dock-chip-{}", node.id)))
                            .items_center()
                            .gap_1p5()
                            .px_2p5()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(chip_bg)
                            .border_1()
                            .border_color(chip_border)
                            .tooltip(move |window, cx| {
                                Tooltip::new(SharedString::from(chip_tip.clone())).build(window, cx)
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .size_2()
                                    .rounded_full()
                                    .bg(node.color),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if is_sel { theme::text() } else { theme::text_secondary() })
                                    .truncate()
                                    .max_w(px(110.0))
                                    .child(node.name.clone()),
                            )
                            .when(node.is_excited, |chip| {
                                let phase_label = match node.live_phase {
                                    Some(hadron_lattice::live::Doing::Thinking) => "thinking",
                                    Some(hadron_lattice::live::Doing::Working) => "exec",
                                    Some(hadron_lattice::live::Doing::Planning) => "planning",
                                    Some(hadron_lattice::live::Doing::Speaking) => "speaking",
                                    Some(hadron_lattice::live::Doing::Gating) => "gating",
                                    None => "active",
                                };
                                chip.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(p_color.opacity(0.18))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(p_color)
                                        .child(phase_label),
                                )
                            })
                            .when_some(node.elapsed_secs.filter(|_| node.is_excited), |chip, secs| {
                                chip.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(super::chat::format_duration(secs as i64)),
                                )
                            })
                            .hover(|s| s.border_color(theme::accent()).bg(theme::surface_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.visualizer_selected_quark = Some(qid.clone());
                                let (snap_yaw, snap_pitch) = focus_angles_for_spherical(th, ph);
                                this.visualizer_yaw = snap_yaw;
                                this.visualizer_pitch = snap_pitch;
                                this.visualizer_auto_spin = false;
                                cx.notify();
                            }))
                    }))
            )
        };

        // Selected Quark Focus Card (bottom overlay)
        let selected_node_info = selected_quark.as_ref().and_then(|qid| {
            nodes.iter().find(|n| &n.id == qid).cloned()
        });

        let selected_hud = selected_node_info.map(|node| {
            let qid_for_info = node.id.clone();
            let (state_icon, state_label) =
                phase_status_icon_and_label(node.is_excited, node.is_enabled, node.live_phase);

            let ctx_opt = self.latest_context(&node.id);
            let telemetry_str = if let Some(ctx) = ctx_opt {
                format!(
                    "Context: {} / {} ({:.0}%) · {} tokens",
                    format_num(ctx.used_tokens as u64),
                    format_num(ctx.context_window_size as u64),
                    ctx.used_percentage,
                    format_num(node.tokens),
                )
            } else if node.tokens > 0 {
                format!("Spend: {} tokens", format_num(node.tokens))
            } else {
                "Spend: 0 tokens".to_string()
            };

            let topology_tier = if node.is_seated {
                "Primary Swarm (Inner 1.0x)"
            } else {
                "Swarm Catalogue (Outer 1.28x)"
            };

            let phase_color = phase_halo_color(node.live_phase);
            let phase_rgba: gpui::Rgba = phase_color.into();

            h_flex()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .flex_wrap()
                .gap_2()
                .justify_between()
                .items_center()
                .p_3()
                .bg(theme::glass_card())
                .border_t_1()
                .border_color(theme::hairline_border())
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .flex_shrink_0()
                                .size_4()
                                .rounded_full()
                                .bg(node.color)
                                .border_2()
                                .border_color(if node.is_excited { phase_rgba } else { theme::border() }),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .flex_wrap()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::text())
                                                .truncate()
                                                .child(node.name),
                                        )
                                        .when(node.is_orchestrator, |this| {
                                             this.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(theme::warning().opacity(0.2))
                                                    .text_xs()
                                                    .text_color(theme::warning())
                                                    .child("Orchestrator"),
                                            )
                                        })
                                        .child(
                                            h_flex()
                                                .flex_shrink_0()
                                                .items_center()
                                                .gap_1()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(if node.is_excited { phase_rgba.opacity(0.18).into() } else { theme::bg_elevated() })
                                                .border_1()
                                                .border_color(if node.is_excited { phase_rgba.opacity(0.4).into() } else { theme::hairline_border() })
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(if node.is_excited { phase_rgba.into() } else { theme::text_muted() })
                                                .child(if let Some(icon) = state_icon {
                                                    Icon::new(icon)
                                                        .xsmall()
                                                        .text_color(phase_rgba)
                                                        .into_any_element()
                                                } else if node.is_enabled {
                                                    div()
                                                        .size_2()
                                                        .rounded_full()
                                                        .bg(theme::success())
                                                        .into_any_element()
                                                } else {
                                                    div()
                                                        .size_2()
                                                        .rounded_full()
                                                        .border_1()
                                                        .border_color(theme::text_muted())
                                                        .into_any_element()
                                                })
                                                .child(state_label),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .gap_2()
                                        .items_center()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(
                                            div()
                                                .truncate()
                                                .child(format!("{} · {} · {} · {}", node.id, node.model, topology_tier, telemetry_str)),
                                        ),
                                )
                                .when_some(node.live_detail, |this, detail| {
                                    this.child(
                                        h_flex()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .gap_1p5()
                                            .items_center()
                                            .text_xs()
                                            .child(div().flex_shrink_0().font_weight(gpui::FontWeight::SEMIBOLD).text_color(phase_color).child("Action:"))
                                            .child(div().truncate().text_color(theme::text()).child(detail)),
                                    )
                                })
                                .when_some(node.task_title, |this, task| {
                                    this.child(
                                        h_flex()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .gap_1p5()
                                            .items_center()
                                            .text_xs()
                                            .child(div().flex_shrink_0().font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme::accent()).child("Task:"))
                                            .child(div().truncate().text_color(theme::text_secondary()).child(task)),
                                    )
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap_1p5()
                        .child(
                            widgets::chip_button("vis-open-info")
                                .tooltip(|window, cx| {
                                    Tooltip::new("Open quark details and configuration")
                                        .build(window, cx)
                                })
                                .child(Icon::new(IconName::Info).xsmall())
                                .child("View Details")
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.open_quark_info(qid_for_info.clone(), InfoTab::Home, cx);
                                })),
                        )
                        .child(
                            widgets::chip_button("close-quark-inspector")
                                .tooltip(|window, cx| {
                                    Tooltip::new("Dismiss quark selection").build(window, cx)
                                })
                                .child(Icon::new(IconName::Close).xsmall())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.visualizer_selected_quark = None;
                                    cx.notify();
                                })),
                        ),
                )
        });

        let hover_hud = hovered_quark
            .as_ref()
            .and_then(|qid| nodes.iter().find(|n| &n.id == qid))
            .map(swarm_3d_hover_hud_chip);

        let sphere_radius = base_radius;
        let nodes_for_canvas = nodes.clone();
        let hit_nodes_for_canvas = self.visualizer_hit_nodes.clone();
        let hovered_quark_for_canvas = hovered_quark.clone();

        // 3D Canvas Rendering
        let canvas_elem = canvas(
            move |bounds, _, _| bounds,
            move |bounds, _, window, cx| {
                let w = bounds.size.width;
                let h = bounds.size.height;
                let cx_pt = bounds.origin.x + w / 2.0;
                let cy_pt = bounds.origin.y + h / 2.0;
                let cx_f32 = f32::from(cx_pt);
                let cy_f32 = f32::from(cy_pt);
                let distance = 420.0;

                let star_rot = Rotation3D::new(yaw * 0.4, pitch * 0.4);

                // -------------------------------------------------------------
                // 1. Ambient Cosmic Deep-Space Star Dust Field (Precomputed)
                // -------------------------------------------------------------
                for star in STAR_FIELD.iter() {
                    let p = star_rot.transform(star.unit_p.scale(sphere_radius));
                    let (sx, sy, z, scale) = p.project(cx_f32, cy_f32, distance);

                    let star_dist = sphere_radius * star.star_dist_mult;
                    let shimmer = 0.25 + 0.75 * (time_secs * 2.2 + star.seed * 1.4).sin().abs();
                    let depth_a = ((z + star_dist) / (2.0 * star_dist)).clamp(0.15, 0.9);
                    let star_r = px((1.0 + (star.seed % 2.0) * 0.6) * scale);

                    let star_bounds = Bounds {
                        origin: point(px(sx) - star_r, px(sy) - star_r),
                        size: size(star_r * 2.0, star_r * 2.0),
                    };

                    let star_color = match star.color_type {
                        0 => palette.star_primary.opacity(depth_a * shimmer),
                        1 => palette.star_secondary.opacity(depth_a * shimmer),
                        _ => palette.star_sparkle.opacity(depth_a * shimmer),
                    };

                    window.paint_quad(fill(star_bounds, star_color).corner_radii(star_r));
                }

                // -------------------------------------------------------------
                // 2. Cosmic Singularity Core (Multi-layered energy nebula)
                // -------------------------------------------------------------
                let core_pulse = 0.85 + 0.15 * (time_secs * 2.6).sin();
                let core_center = point(cx_pt, cy_pt);

                // Layer A: Outer Nebula Glow Haze
                let r_nebula = px(sphere_radius * 0.65 * core_pulse);
                let nebula_bounds = Bounds {
                    origin: point(core_center.x - r_nebula, core_center.y - r_nebula),
                    size: size(r_nebula * 2.0, r_nebula * 2.0),
                };
                window.paint_quad(
                    fill(nebula_bounds, palette.core_nebula.opacity(core_pulse)).corner_radii(r_nebula),
                );

                // Layer B: Cosmic Energy Corona
                let r_corona = px(sphere_radius * 0.40 * core_pulse);
                let corona_bounds = Bounds {
                    origin: point(core_center.x - r_corona, core_center.y - r_corona),
                    size: size(r_corona * 2.0, r_corona * 2.0),
                };
                window.paint_quad(
                    fill(corona_bounds, palette.core_corona.opacity(core_pulse)).corner_radii(r_corona),
                );

                // Layer C: Inner Quantum Radiant Core
                let r_inner = px(sphere_radius * 0.18 * core_pulse);
                let inner_bounds = Bounds {
                    origin: point(core_center.x - r_inner, core_center.y - r_inner),
                    size: size(r_inner * 2.0, r_inner * 2.0),
                };
                window.paint_quad(
                    fill(inner_bounds, palette.core_inner.opacity(core_pulse)).corner_radii(r_inner),
                );

                // Layer D: Singularity Point
                let r_center = px(sphere_radius * 0.06 * core_pulse);
                let center_bounds = Bounds {
                    origin: point(core_center.x - r_center, core_center.y - r_center),
                    size: size(r_center * 2.0, r_center * 2.0),
                };
                window.paint_quad(
                    fill(center_bounds, palette.core_center.opacity(core_pulse)).corner_radii(r_center),
                );

                // -------------------------------------------------------------
                // 3. Fibonacci Constellation Mesh (Precomputed Static Topology)
                // -------------------------------------------------------------
                let mut lattice_projected = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); LATTICE_COUNT];
                for i in 0..LATTICE_COUNT {
                    let p = rot.transform(LATTICE_UNIT_NODES[i].scale(sphere_radius));
                    let (sx, sy, z, scale) = p.project(cx_f32, cy_f32, distance);
                    lattice_projected[i] = (sx, sy, z, scale);
                }

                // Batch front and back lattice wireframe edges into compound paths
                let mut front_builder = PathBuilder::stroke(px(1.0));
                let mut back_builder = PathBuilder::stroke(px(0.75));
                let mut has_front = false;
                let mut has_back = false;

                for &(i, j) in LATTICE_STATIC_EDGES.iter() {
                    let (sx1, sy1, z1, _) = lattice_projected[i];
                    let (sx2, sy2, z2, _) = lattice_projected[j];
                    let avg_z = (z1 + z2) * 0.5;

                    if avg_z > -0.15 * sphere_radius {
                        front_builder.move_to(point(px(sx1), px(sy1)));
                        front_builder.line_to(point(px(sx2), px(sy2)));
                        has_front = true;
                    } else {
                        back_builder.move_to(point(px(sx1), px(sy1)));
                        back_builder.line_to(point(px(sx2), px(sy2)));
                        has_back = true;
                    }
                }

                if has_back {
                    if let Ok(path) = back_builder.build() {
                        window.paint_path(path, palette.lattice_back);
                    }
                }
                if has_front {
                    if let Ok(path) = front_builder.build() {
                        window.paint_path(path, palette.lattice_front);
                    }
                }

                // Draw glowing neural data dots on lattice vertices
                for (ix, (sx, sy, z, scale)) in lattice_projected.iter().enumerate() {
                    let depth_factor = ((*z + sphere_radius) / (2.0 * sphere_radius)).clamp(0.1, 1.0);
                    let shimmer = 0.5 + 0.5 * (time_secs * 3.0 + (ix as f32 * 0.8)).sin();
                    let dot_r = px((1.3 + shimmer * 0.8) * scale);
                    let dot_center = point(px(*sx), px(*sy));

                    let dot_bounds = Bounds {
                        origin: point(dot_center.x - dot_r, dot_center.y - dot_r),
                        size: size(dot_r * 2.0, dot_r * 2.0),
                    };

                    if *z > 0.0 {
                        // Front-facing glowing node
                        let halo_r = dot_r * 1.8;
                        let halo_bounds = Bounds {
                            origin: point(dot_center.x - halo_r, dot_center.y - halo_r),
                            size: size(halo_r * 2.0, halo_r * 2.0),
                        };
                        window.paint_quad(
                            fill(halo_bounds, palette.lattice_node_halo.opacity(depth_factor * shimmer))
                                .corner_radii(halo_r),
                        );
                        window.paint_quad(
                            fill(dot_bounds, palette.lattice_node_front.opacity(depth_factor))
                                .corner_radii(dot_r),
                        );
                    } else {
                        // Back-facing subtle node
                        window.paint_quad(
                            fill(dot_bounds, palette.lattice_node_back.opacity(depth_factor))
                                .corner_radii(dot_r),
                        );
                    }
                }

                // -------------------------------------------------------------
                // 4. Batched Wireframe Latitude Parallels & Longitude Meridians
                // -------------------------------------------------------------
                let mut lat_builder = PathBuilder::stroke(px(0.85));
                for ring in LATITUDE_UNIT_RINGS.iter() {
                    let mut first = true;
                    for &unit_p in ring.iter() {
                        let p = rot.transform(unit_p.scale(sphere_radius));
                        let (sx, sy, _, _) = p.project(cx_f32, cy_f32, distance);
                        if first {
                            lat_builder.move_to(point(px(sx), px(sy)));
                            first = false;
                        } else {
                            lat_builder.line_to(point(px(sx), px(sy)));
                        }
                    }
                }
                if let Ok(path) = lat_builder.build() {
                    window.paint_path(path, palette.latitude_ring);
                }

                let mut mer_builder = PathBuilder::stroke(px(0.85));
                for meridian in LONGITUDE_UNIT_MERIDIANS.iter() {
                    let mut first = true;
                    for &unit_p in meridian.iter() {
                        let p = rot.transform(unit_p.scale(sphere_radius));
                        let (sx, sy, _, _) = p.project(cx_f32, cy_f32, distance);
                        if first {
                            mer_builder.move_to(point(px(sx), px(sy)));
                            first = false;
                        } else {
                            mer_builder.line_to(point(px(sx), px(sy)));
                        }
                    }
                }
                if let Ok(path) = mer_builder.build() {
                    window.paint_path(path, palette.meridian_ring);
                }

                // -------------------------------------------------------------
                // 5. Inclined Celestial Equator & Orbiting Quantum Photons
                // -------------------------------------------------------------
                let mut belt_builder = PathBuilder::stroke(px(1.1));
                let mut belt_first = true;
                for &unit_p in BELT_UNIT_RING.iter() {
                    let p = rot.transform(unit_p.scale(sphere_radius));
                    let (sx, sy, _, _) = p.project(cx_f32, cy_f32, distance);
                    if belt_first {
                        belt_builder.move_to(point(px(sx), px(sy)));
                        belt_first = false;
                    } else {
                        belt_builder.line_to(point(px(sx), px(sy)));
                    }
                }
                if let Ok(path) = belt_builder.build() {
                    window.paint_path(path, palette.belt_ring);
                }

                // Traveling quantum photons along the inclined celestial ring
                let belt_radius = sphere_radius * 1.18;
                let belt_tilt = 28.0 * (PI / 180.0);
                for k in 0..16 {
                    let phi = 2.0 * PI * (((k as f32 / 16.0) + time_secs * 0.14) % 1.0);
                    let p = rot.transform(
                        Point3D::from_spherical(belt_radius, 0.0, phi).rotate_z(belt_tilt),
                    );
                    let (sx, sy, z, scale) = p.project(cx_f32, cy_f32, distance);

                    let depth_factor = ((z + belt_radius) / (2.0 * belt_radius)).clamp(0.15, 1.0);
                    let photon_r = px((2.0 + (k % 3) as f32 * 0.8) * scale);
                    let photon_center = point(px(sx), px(sy));

                    let halo_r = photon_r * 2.2;
                    let halo_bounds = Bounds {
                        origin: point(photon_center.x - halo_r, photon_center.y - halo_r),
                        size: size(halo_r * 2.0, halo_r * 2.0),
                    };
                    window.paint_quad(
                        fill(halo_bounds, palette.photon_halo.opacity(depth_factor)).corner_radii(halo_r),
                    );

                    let photon_bounds = Bounds {
                        origin: point(photon_center.x - photon_r, photon_center.y - photon_r),
                        size: size(photon_r * 2.0, photon_r * 2.0),
                    };
                    window.paint_quad(
                        fill(photon_bounds, palette.photon_core.opacity(depth_factor)).corner_radii(photon_r),
                    );
                }

                // -------------------------------------------------------------
                // 6. Project and Depth-Sort Swarm Quark Nodes
                // -------------------------------------------------------------
                let mut projected_nodes = nodes_for_canvas.clone();
                for node in &mut projected_nodes {
                    let (sx, sy, z, scale) = node.point_3d.project(cx_f32, cy_f32, distance);
                    node.screen_x = sx;
                    node.screen_y = sy;
                    node.z_depth = z;
                    node.scale = scale;
                }

                // Sort back-to-front for correct alpha blending and rendering
                projected_nodes.sort_by(|a, b| a.z_depth.partial_cmp(&b.z_depth).unwrap_or(std::cmp::Ordering::Equal));

                if let Ok(mut hit_nodes) = hit_nodes_for_canvas.try_borrow_mut() {
                    hit_nodes.clear();
                    for node in &projected_nodes {
                        hit_nodes.push((node.id.clone(), node.screen_x, node.screen_y));
                    }
                }

                // -------------------------------------------------------------
                // 7. Active Delegation Streams (In-flight tasks only)
                // -------------------------------------------------------------
                for (from_id, to_id) in &active_tasks {
                    if let (Some(from_node), Some(to_node)) = (
                        projected_nodes.iter().find(|n| &n.id == from_id),
                        projected_nodes.iter().find(|n| &n.id == to_id),
                    ) {
                        let mut builder = PathBuilder::stroke(px(1.8));
                        builder.move_to(point(px(from_node.screen_x), px(from_node.screen_y)));
                        let mid_x = (from_node.screen_x + to_node.screen_x) * 0.5;
                        let mid_y = (from_node.screen_y + to_node.screen_y) * 0.5 - 32.0 * from_node.scale;
                        builder.cubic_bezier_to(
                            point(px(to_node.screen_x), px(to_node.screen_y)),
                            point(px(mid_x), px(mid_y)),
                            point(px(mid_x), px(mid_y)),
                        );

                        if let Ok(path) = builder.build() {
                            window.paint_path(path, palette.delegation_stream);
                        }

                        if let Some((wing_l, tip, wing_r)) = bezier_delegation_arrowhead(
                            (from_node.screen_x, from_node.screen_y),
                            (mid_x, mid_y),
                            (to_node.screen_x, to_node.screen_y),
                            to_node.radius * to_node.scale,
                            to_node.scale,
                        ) {
                            let mut arrow_builder = PathBuilder::stroke(px(1.8));
                            arrow_builder.move_to(point(px(wing_l.0), px(wing_l.1)));
                            arrow_builder.line_to(point(px(tip.0), px(tip.1)));
                            arrow_builder.line_to(point(px(wing_r.0), px(wing_r.1)));
                            if let Ok(arrow_path) = arrow_builder.build() {
                                window.paint_path(arrow_path, palette.delegation_stream);
                            }
                        }

                        // Traveling energy packet along bezier stream
                        let t_stream = (time_secs * 1.5) % 1.0;
                        let inv_t = 1.0 - t_stream;
                        let pkt_x = inv_t * inv_t * from_node.screen_x + 2.0 * inv_t * t_stream * mid_x + t_stream * t_stream * to_node.screen_x;
                        let pkt_y = inv_t * inv_t * from_node.screen_y + 2.0 * inv_t * t_stream * mid_y + t_stream * t_stream * to_node.screen_y;
                        let pkt_r = px(3.2 * from_node.scale);
                        let pkt_bounds = Bounds {
                            origin: point(px(pkt_x) - pkt_r, px(pkt_y) - pkt_r),
                            size: size(pkt_r * 2.0, pkt_r * 2.0),
                        };
                        window.paint_quad(fill(pkt_bounds, palette.delegation_packet).corner_radii(pkt_r));
                    }
                }

                // -------------------------------------------------------------
                // 8. Draw Depth-Scaled Quark Nodes with Excitation / Crown Halos
                // -------------------------------------------------------------
                for node in &projected_nodes {
                    let radius = px(node.radius * node.scale);
                    let center = point(px(node.screen_x), px(node.screen_y));
                    let bounds = Bounds {
                        origin: point(center.x - radius, center.y - radius),
                        size: size(radius * 2.0, radius * 2.0),
                    };

                    let max_dist = sphere_radius * if node.is_seated { 1.0 } else { 1.28 };
                    let depth_alpha = ((node.z_depth + max_dist) / (2.0 * max_dist)).clamp(0.20, 1.0);
                    let is_selected = selected_quark.as_deref() == Some(node.id.as_str());
                    let is_hovered = hovered_quark_for_canvas.as_deref() == Some(node.id.as_str());

                    // Crisp Vector Reticle (Selection & Hover)
                    paint_swarm_reticle(
                        window,
                        center,
                        radius,
                        is_selected,
                        is_hovered,
                        depth_alpha,
                        &palette,
                    );

                    // Active Excitation Wave Halos & Phase Special Effects
                    if node.is_excited {
                        let halo_color = phase_halo_color(node.live_phase);

                        let pulse1 = ((time_secs * 5.0).sin() * 0.25 + 0.85) as f32;
                        let halo1_r = radius * (1.9 * pulse1);
                        let halo1_bounds = Bounds {
                            origin: point(center.x - halo1_r, center.y - halo1_r),
                            size: size(halo1_r * 2.0, halo1_r * 2.0),
                        };
                        window.paint_quad(
                            fill(halo1_bounds, halo_color.opacity(0.30 * depth_alpha)).corner_radii(halo1_r),
                        );

                        let pulse2 = (((time_secs * 5.0) - 1.2).sin() * 0.25 + 0.85) as f32;
                        let halo2_r = radius * (2.7 * pulse2);
                        let halo2_bounds = Bounds {
                            origin: point(center.x - halo2_r, center.y - halo2_r),
                            size: size(halo2_r * 2.0, halo2_r * 2.0),
                        };
                        window.paint_quad(
                            fill(halo2_bounds, halo_color.opacity(0.15 * depth_alpha)).corner_radii(halo2_r),
                        );

                        // Phase-specific effects
                        match node.live_phase {
                            Some(hadron_lattice::live::Doing::Working) => {
                                // Orbiting tool satellite particle
                                let sat_angle = (time_secs * 4.5) % (2.0 * PI);
                                let sat_dist = radius + px(11.0 * node.scale);
                                let sat_dist_f = f32::from(sat_dist);
                                let sat_x = center.x + px(sat_dist_f * sat_angle.cos());
                                let sat_y = center.y + px(sat_dist_f * sat_angle.sin());
                                let sat_r = px(2.2 * node.scale);
                                let sat_bounds = Bounds {
                                    origin: point(sat_x - sat_r, sat_y - sat_r),
                                    size: size(sat_r * 2.0, sat_r * 2.0),
                                };
                                window.paint_quad(
                                    fill(sat_bounds, theme::info().opacity(0.95 * depth_alpha)).corner_radii(sat_r),
                                );
                                let sat_aura_r = sat_r * 1.8;
                                let sat_aura_bounds = Bounds {
                                    origin: point(sat_x - sat_aura_r, sat_y - sat_aura_r),
                                    size: size(sat_aura_r * 2.0, sat_aura_r * 2.0),
                                };
                                window.paint_quad(
                                    fill(sat_aura_bounds, theme::info().opacity(0.35 * depth_alpha)).corner_radii(sat_aura_r),
                                );
                            }
                            Some(hadron_lattice::live::Doing::Gating) => {
                                // Energy beam to central singularity core
                                let mut beam = PathBuilder::stroke(px(2.0 * node.scale));
                                beam.move_to(center);
                                beam.line_to(point(cx_pt, cy_pt));
                                if let Ok(path) = beam.build() {
                                    window.paint_path(path, theme::info().opacity(0.65 * depth_alpha));
                                }
                            }
                            Some(hadron_lattice::live::Doing::Speaking) => {
                                // Amber broadcast wave expansion
                                let speak_pulse = ((time_secs * 3.5).sin() * 0.35 + 0.85) as f32;
                                let speak_r = radius * (3.5 * speak_pulse);
                                let speak_bounds = Bounds {
                                    origin: point(center.x - speak_r, center.y - speak_r),
                                    size: size(speak_r * 2.0, speak_r * 2.0),
                                };
                                window.paint_quad(
                                    fill(speak_bounds, theme::warning().opacity(0.14 * depth_alpha)).corner_radii(speak_r),
                                );
                            }
                            _ => {}
                        }
                    }

                    // Orchestrator Golden Crown Halo
                    if node.is_orchestrator {
                        let crown_r = radius + px(4.0);
                        let crown_bounds = Bounds {
                            origin: point(center.x - crown_r, center.y - crown_r),
                            size: size(crown_r * 2.0, crown_r * 2.0),
                        };
                        window.paint_quad(
                            fill(crown_bounds, theme::warning().opacity(0.40 * depth_alpha)).corner_radii(crown_r),
                        );
                    }

                    // Outer Canvas-Matched Rim
                    let border_r = radius + px(1.8);
                    let border_bounds = Bounds {
                        origin: point(center.x - border_r, center.y - border_r),
                        size: size(border_r * 2.0, border_r * 2.0),
                    };
                    window.paint_quad(
                        fill(border_bounds, palette.node_rim).corner_radii(border_r),
                    );

                    // Core Quark Node Disk (dimmer for catalogue shell)
                    let node_color = if node.is_seated {
                        node.color.opacity(depth_alpha)
                    } else {
                        node.color.opacity(depth_alpha * if palette.is_dark { 0.45 } else { 0.58 })
                    };
                    window.paint_quad(fill(bounds, node_color).corner_radii(radius));

                    // Specular Center Pinpoint
                    if node.is_seated {
                        let spec_r = radius * 0.35;
                        let spec_bounds = Bounds {
                            origin: point(center.x - spec_r * 0.7, center.y - spec_r * 0.7),
                            size: size(spec_r * 1.4, spec_r * 1.4),
                        };
                        window.paint_quad(
                            fill(spec_bounds, palette.node_specular.opacity(depth_alpha)).corner_radii(spec_r),
                        );
                    }
                }

                // -------------------------------------------------------------
                // 9. Bounded Depth-Ordered @name Pill Tags (Seated / Hovered / Selected)
                // -------------------------------------------------------------
                let bounds_left = f32::from(bounds.origin.x);
                let bounds_top = f32::from(bounds.origin.y);
                let bounds_right = bounds_left + f32::from(bounds.size.width);
                let bounds_bottom = bounds_top + f32::from(bounds.size.height);

                if bounds_right - bounds_left > 80.0 && bounds_bottom - bounds_top > 60.0 {
                    let label_font = window.text_style().font();
                    let label_font_size = px(10.5);
                    let label_line_h = px(14.0);
                    let pill_h = 17.0f32;

                    struct PreparedSwarmLabel {
                        box_spec: SwarmLabelBox,
                        shaped: gpui::ShapedLine,
                        bg: Hsla,
                        border: Hsla,
                    }

                    let mut prepared: Vec<PreparedSwarmLabel> = Vec::new();
                    let mut label_boxes: Vec<SwarmLabelBox> = Vec::new();

                    for node in projected_nodes.iter() {
                        let is_selected = selected_quark.as_deref() == Some(node.id.as_str());
                        let is_hovered =
                            hovered_quark_for_canvas.as_deref() == Some(node.id.as_str());
                        if !node.is_seated && !is_selected && !is_hovered {
                            continue;
                        }

                        let max_dist = sphere_radius * if node.is_seated { 1.0 } else { 1.28 };
                        let raw_depth =
                            ((node.z_depth + max_dist) / (2.0 * max_dist)).clamp(0.0, 1.0);
                        let label_alpha = if is_selected || is_hovered {
                            1.0
                        } else {
                            0.55 + 0.45 * raw_depth
                        };

                        let tag = format_swarm_label_tag(&node.name, 14);
                        let text_color = palette.label_text.opacity(label_alpha);
                        let run = TextRun {
                            len: tag.len(),
                            font: label_font.clone(),
                            color: text_color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(
                            SharedString::from(tag),
                            label_font_size,
                            &[run],
                            None,
                        );
                        let pill_w = (f32::from(shaped.width()) + 12.0).max(28.0);
                        let r_px = node.radius * node.scale;

                        let x = (node.screen_x - pill_w * 0.5)
                            .clamp(bounds_left + 6.0, (bounds_right - pill_w - 6.0).max(bounds_left + 6.0));
                        let below_y = node.screen_y + r_px + 7.0;
                        let above_y = node.screen_y - r_px - 7.0 - pill_h;
                        let raw_y = if below_y + pill_h > bounds_bottom - 38.0 && above_y >= bounds_top + 6.0 {
                            above_y
                        } else {
                            below_y
                        };
                        let y = raw_y.clamp(
                            bounds_top + 6.0,
                            (bounds_bottom - pill_h - 6.0).max(bounds_top + 6.0),
                        );

                        let is_active = is_selected || is_hovered;
                        let bg = if is_active {
                            palette.label_bg_active.opacity(label_alpha)
                        } else {
                            palette.label_bg.opacity(label_alpha)
                        };
                        let border = if is_active {
                            palette.label_border_active.opacity(label_alpha)
                        } else {
                            palette.label_border.opacity(label_alpha)
                        };

                        let box_spec = SwarmLabelBox {
                            z_depth: node.z_depth,
                            x,
                            y,
                            w: pill_w,
                            h: pill_h,
                            priority: is_active,
                        };
                        label_boxes.push(box_spec);
                        prepared.push(PreparedSwarmLabel {
                            box_spec,
                            shaped,
                            bg,
                            border,
                        });
                    }

                    for idx in select_non_overlapping_swarm_labels(&label_boxes, MAX_SWARM_3D_LABELS) {
                        let item = &prepared[idx];
                        let b = item.box_spec;
                        let pill_bounds = Bounds {
                            origin: point(px(b.x), px(b.y)),
                            size: size(px(b.w), px(b.h)),
                        };
                        window.paint_quad(quad(
                            pill_bounds,
                            px(5.0),
                            item.bg,
                            px(1.0),
                            item.border,
                            BorderStyle::Solid,
                        ));
                        let _ = item.shaped.paint(
                            point(px(b.x + 6.0), px(b.y + 1.5)),
                            label_line_h,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }
            },
        )
        .size_full();

        // Node angles map for canvas click-to-snap rotation
        let node_angles_map: std::collections::HashMap<String, (f32, f32)> = nodes
            .iter()
            .map(|n| (n.id.clone(), (n.theta, n.phi)))
            .collect();

        // Canvas container with mouse drag rotation, scroll zoom, hover radar, and click-to-select / clear
        let canvas_container = div()
            .id("swarm-3d-canvas-viewport")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .cursor_grab()
            .on_hover(cx.listener(|this, is_hovered: &bool, _window, cx| {
                if !*is_hovered && this.visualizer_hovered_quark.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _window, _cx| {
                    this.visualizer_drag_moved = false;
                    this.visualizer_last_mouse = Some(ev.position);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseUpEvent, _window, cx| {
                    let had_canvas_mouse_down = this.visualizer_last_mouse.take().is_some();
                    let moved = std::mem::replace(&mut this.visualizer_drag_moved, false);
                    if had_canvas_mouse_down && !moved {
                        let clicked_quark = find_closest_hit_node(
                            &this.visualizer_hit_nodes.borrow(),
                            f32::from(ev.position.x),
                            f32::from(ev.position.y),
                            SWARM_3D_HIT_RADIUS_PX,
                        );

                        if let Some(qid) = clicked_quark {
                            this.visualizer_selected_quark = Some(qid.clone());
                            if let Some(&(th, ph)) = node_angles_map.get(&qid) {
                                let (snap_yaw, snap_pitch) = focus_angles_for_spherical(th, ph);
                                this.visualizer_yaw = snap_yaw;
                                this.visualizer_pitch = snap_pitch;
                                this.visualizer_auto_spin = false;
                            }
                            cx.notify();
                        } else if this.visualizer_selected_quark.take().is_some() {
                            cx.notify();
                        }
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _ev: &gpui::MouseUpEvent, _window, _cx| {
                    this.visualizer_last_mouse = None;
                    this.visualizer_drag_moved = false;
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _window, cx| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    if let Some(last_pos) = this.visualizer_last_mouse {
                        let dx = f32::from(ev.position.x - last_pos.x);
                        let dy = f32::from(ev.position.y - last_pos.y);
                        if this.visualizer_drag_moved || (dx * dx + dy * dy) > 4.0 {
                            this.visualizer_drag_moved = true;
                            this.visualizer_auto_spin = false;
                            this.visualizer_yaw += dx * 0.008;
                            this.visualizer_pitch =
                                (this.visualizer_pitch - dy * 0.008).clamp(-1.45, 1.45);
                            this.visualizer_last_mouse = Some(ev.position);
                            cx.notify();
                        }
                    }
                } else {
                    this.visualizer_last_mouse = None;
                    this.visualizer_drag_moved = false;
                    let hovered = find_closest_hit_node(
                        &this.visualizer_hit_nodes.borrow(),
                        f32::from(ev.position.x),
                        f32::from(ev.position.y),
                        SWARM_3D_HIT_RADIUS_PX,
                    );
                    if this.visualizer_hovered_quark != hovered {
                        this.visualizer_hovered_quark = hovered;
                        cx.notify();
                    }
                }
            }))
            .on_scroll_wheel(cx.listener(|this, ev: &gpui::ScrollWheelEvent, _window, cx| {
                let delta = match ev.delta {
                    gpui::ScrollDelta::Lines(d) => d.y * 0.1,
                    gpui::ScrollDelta::Pixels(d) => f32::from(d.y) * 0.002,
                };
                this.visualizer_zoom = (this.visualizer_zoom + delta).clamp(0.5, 3.0);
                cx.notify();
            }))
            .child(canvas_elem)
            .children(hover_hud)
            .child(swarm_3d_legend_pill());

        v_flex()
            .id("visualizer-container")
            .size_full()
            .bg(theme::canvas_base())
            .child(header)
            .children(activity_dock)
            .child(canvas_container)
            .children(selected_hud)
            .child(self.render_split_canvas_section(cx))
    }
}

pub use crate::workspace_io::{
    compute_nucleus_graph_fingerprint, CachedCrateGraph, VisualizerGraphsDiskCache,
};
#[cfg(test)]
use crate::workspace_io::{
    compute_crate_graph_fingerprint, compute_features_fingerprint, CachedFeatureGraph,
    VISUALIZER_GRAPHS_SCHEMA_VERSION,
};

/// Computes normalized viewport coordinates `(u, v)` in `[0.16, 0.84]` for each crate position
/// so that both the Bezier dependency canvas and the positioned crate node cards share the exact
/// same anchor points regardless of container resize.
pub(crate) fn compute_normalized_crate_coords(
    crate_positions: &HashMap<String, (f32, f32)>,
) -> HashMap<String, (f32, f32)> {
    if crate_positions.is_empty() {
        return HashMap::new();
    }

    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;

    for &(x, y) in crate_positions.values() {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }

    let span_x = max_x - min_x;
    let span_y = max_y - min_y;

    let mut out = HashMap::with_capacity(crate_positions.len());
    for (name, &(x, y)) in crate_positions {
        let u = if span_x.abs() < 1e-3 {
            0.5
        } else {
            0.22 + ((x - min_x) / span_x) * 0.56
        };
        let v = if span_y.abs() < 1e-3 {
            0.5
        } else {
            0.16 + ((y - min_y) / span_y) * 0.68
        };
        out.insert(name.clone(), (u, v));
    }
    out
}

impl super::Chamber {
    pub(super) fn visualizer_mode_switcher_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current_mode = self.visualizer_mode;

        widgets::capsule_tab_bar("vis-mode-bar").children(VisualizerMode::ALL.map(|mode| {
            let is_active = current_mode == mode;
            let mode_label = mode.label();
            let tip = visualizer_mode_tooltip(mode);

            widgets::capsule_tab_pill(format!("vis-mode-{}", mode.index()), is_active)
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .child(mode_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.visualizer_mode = mode;
                    cx.notify();
                }))
        }))
    }

    /// Hydrates `cached_crate_graph`, `cached_nucleus_graph`, and `cached_feature_graph`
    /// immediately off the UI thread, then verifies workspace metadata fingerprints in the
    /// background and rebuilds only stale graphs.
    pub(crate) fn warm_visualizer_graphs(&self, cx: &mut Context<Self>) {
        if self.cached_crate_graph_loading.get()
            || self.cached_nucleus_graph_loading.get()
            || self.cached_feature_graph_loading.get()
        {
            return;
        }
        self.cached_crate_graph_loading.set(true);
        self.cached_nucleus_graph_loading.set(true);
        self.cached_feature_graph_loading.set(true);

        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let need_hydration = self.cached_crate_graph.borrow().is_none()
            || self.cached_nucleus_graph.borrow().is_none()
            || self.cached_feature_graph.borrow().is_none();

        let mut had_crate_in_mem = self.cached_crate_graph.borrow().is_some();
        let mut had_nucleus_in_mem = self
            .cached_nucleus_graph
            .borrow()
            .as_ref()
            .is_some_and(|ng| ng.nodes.is_empty() || !ng.note_bodies.is_empty());
        let mut had_feature_in_mem = self.cached_feature_graph.borrow().is_some();

        cx.spawn(async move |this, cx| {
            // Phase 1: Fast disk cache load so tabs render immediately at startup
            let repo_for_load = repo_root.clone();
            let mut disk_cache = cx
                .background_executor()
                .spawn(async move { VisualizerGraphsDiskCache::load(&repo_for_load) })
                .await;

            if need_hydration {
                let hydrated_crate = disk_cache.crate_graph.clone();
                let hydrated_nucleus = disk_cache.nucleus_graph.clone();
                let hydrated_feature = disk_cache.feature_graph.clone();
                let hydrated_feature_fp = disk_cache.feature_fingerprint;
                let _ = this.update(cx, |chamber, cx| {
                    let mut hydrated = false;
                    if chamber.cached_crate_graph.borrow().is_none() {
                        if let Some(cg) = hydrated_crate {
                            *chamber.cached_crate_graph.borrow_mut() = Some(cg);
                            hydrated = true;
                        }
                    }
                    if chamber.cached_nucleus_graph.borrow().is_none() {
                        if let Some(ng) = hydrated_nucleus {
                            *chamber.cached_nucleus_graph.borrow_mut() = Some(ng);
                            hydrated = true;
                        }
                    }
                    if chamber.cached_feature_graph.borrow().is_none() {
                        if let Some(fg) = hydrated_feature {
                            *chamber.cached_feature_graph.borrow_mut() = Some(fg);
                            if let Some(fp) = hydrated_feature_fp {
                                chamber.cached_features_fingerprint = fp;
                            }
                            hydrated = true;
                        }
                    }
                    had_crate_in_mem = chamber.cached_crate_graph.borrow().is_some();
                    had_nucleus_in_mem = chamber
                        .cached_nucleus_graph
                        .borrow()
                        .as_ref()
                        .is_some_and(|ng| ng.nodes.is_empty() || !ng.note_bodies.is_empty());
                    had_feature_in_mem = chamber.cached_feature_graph.borrow().is_some();
                    if hydrated {
                        cx.notify();
                    }
                });
            }

            // Phase 2: Check metadata fingerprints in background and rebuild only stale graphs
            let repo_for_revalidate = repo_root.clone();
            let (rebuilt_crate, rebuilt_nucleus, rebuilt_features, nucleus_fp, features_fp) = cx
                .background_executor()
                .spawn(async move {
                    let (cg, ng, fg) = disk_cache.revalidate(
                        &repo_for_revalidate,
                        !had_crate_in_mem,
                        !had_nucleus_in_mem,
                        !had_feature_in_mem,
                    );
                    let fp = compute_nucleus_graph_fingerprint(&repo_for_revalidate);
                    let f_fp = crate::workspace_io::compute_features_fingerprint(&repo_for_revalidate);
                    (cg, ng, fg, fp, f_fp)
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                if let Some(cg) = rebuilt_crate {
                    *chamber.cached_crate_graph.borrow_mut() = Some(cg);
                }
                if let Some(ng) = rebuilt_nucleus {
                    *chamber.cached_nucleus_graph.borrow_mut() = Some(ng);
                }
                if let Some(fg) = rebuilt_features {
                    *chamber.cached_feature_graph.borrow_mut() = Some(fg);
                }
                chamber.cached_nucleus_fingerprint = nucleus_fp;
                chamber.cached_features_fingerprint = features_fp;
                chamber.cached_crate_graph_loading.set(false);
                chamber.cached_nucleus_graph_loading.set(false);
                chamber.cached_feature_graph_loading.set(false);
                cx.notify();
            });
        })
        .detach();
    }

    /// Forces an asynchronous background rebuild of `CachedFeatureGraph` from
    /// `.hadron/nucleus/features.md` and persists it to `.hadron/cache/visualizer_graphs.json`
    /// without blocking the UI thread.
    pub(crate) fn refresh_feature_graph(&self, cx: &mut Context<Self>) {
        if self.cached_feature_graph_loading.get() {
            return;
        }
        self.cached_feature_graph_loading.set(true);
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let repo_for_build = repo_root.clone();
            let (rebuilt, fp) = cx
                .background_executor()
                .spawn(async move {
                    let built = crate::workspace_io::CachedFeatureGraph::build_and_save(&repo_for_build);
                    let fp = crate::workspace_io::compute_features_fingerprint(&repo_for_build);
                    (built, fp)
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                *chamber.cached_feature_graph.borrow_mut() = Some(rebuilt);
                chamber.cached_features_fingerprint = fp;
                chamber.cached_feature_graph_loading.set(false);
                cx.notify();
            });
        })
        .detach();
    }

    /// Forces an asynchronous background rebuild of `CachedNucleusGraph` and updates
    /// `.hadron/cache/visualizer_graphs.json` whenever `.hadron/nucleus/` files change on disk
    /// or the user clicks `Refresh` in the `Nucleus Graph` header HUD.
    pub(crate) fn refresh_nucleus_graph(&self, cx: &mut Context<Self>) {
        self.cached_nucleus_graph_loading.set(true);
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let repo_for_build = repo_root.clone();
            let (rebuilt, fp) = cx
                .background_executor()
                .spawn(async move {
                    let built = super::nucleus_graph::CachedNucleusGraph::build_and_save(&repo_for_build);
                    let fp = compute_nucleus_graph_fingerprint(&repo_for_build);
                    (built, fp)
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                *chamber.cached_nucleus_graph.borrow_mut() = Some(rebuilt);
                chamber.cached_nucleus_fingerprint = fp;
                chamber.cached_nucleus_graph_loading.set(false);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn crates_and_modules_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.cached_crate_graph.borrow().is_none() {
            self.warm_visualizer_graphs(cx);
        }

        let cache_ref = self.cached_crate_graph.borrow();
        let mode_switcher = self.visualizer_mode_switcher_header(cx);

        let Some(cached) = cache_ref.as_ref() else {
            return v_flex()
                .id("crates-modules-container")
                .size_full()
                .bg(theme::canvas_base())
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(theme::hairline_border())
                        .child(mode_switcher),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_4()
                        .child(widgets::empty_state(
                            Some(IconName::Network),
                            "Building Dependency Topology",
                            "Indexing workspace packages, dependency layers, and module imports...",
                        )),
                )
                .into_any_element();
        };
        let selected_crate = self.visualizer_selected_crate.clone();
        let is_revalidating = self.cached_crate_graph_loading.get();
        let palette = SwarmCanvasPalette::for_theme();
        let card_w = crate_node_card_width(self.prefs.inspector_width);

        // Header Stats
        let hud_stats = h_flex()
            .flex_wrap()
            .min_w_0()
            .max_w_full()
            .gap_2()
            .items_center()
            .when(is_revalidating, |this| {
                this.child(
                    div()
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Checking changes…"),
                )
            })
            .child(
                div()
                    .id("crates-stat-packages")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::accent())
                    .tooltip(|window, cx| {
                        Tooltip::new("Workspace crates discovered in Cargo.toml").build(window, cx)
                    })
                    .child(format!("{} Packages", cached.crate_positions.len())),
            )
            .child(
                div()
                    .id("crates-stat-deps")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .tooltip(|window, cx| {
                        Tooltip::new("Inter-crate dependency edges across workspace")
                            .build(window, cx)
                    })
                    .child(format!("{} Dependencies", cached.topology.edges.len())),
            )
            .when(!cached.direct_modified_crates.is_empty(), |this| {
                this.child(
                    div()
                        .id("crates-stat-modified")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::warning().opacity(0.18))
                        .border_1()
                        .border_color(theme::warning().opacity(0.4))
                        .text_xs()
                        .text_color(theme::warning())
                        .tooltip(|window, cx| {
                            Tooltip::new("Crates with uncommitted changes in the workspace")
                                .build(window, cx)
                        })
                        .child(format!("{} Direct Modified", cached.direct_modified_crates.len())),
                )
            })
            .when(!cached.downstream_impacted_crates.is_empty(), |this| {
                this.child(
                    div()
                        .id("crates-stat-impacted")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::info().opacity(0.18))
                        .border_1()
                        .border_color(theme::info().opacity(0.4))
                        .text_xs()
                        .text_color(theme::info())
                        .tooltip(|window, cx| {
                            Tooltip::new("Downstream crates transitively affected by modified crates")
                                .build(window, cx)
                        })
                        .child(format!("{} Downstream Impacted", cached.downstream_impacted_crates.len())),
                )
            });

        let header = h_flex()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex_wrap()
            .gap_2()
            .justify_between()
            .items_center()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme::hairline_border())
            .child(mode_switcher)
            .child(hud_stats);

        if cached.crate_positions.is_empty() {
            return v_flex()
                .id("crates-modules-container")
                .size_full()
                .bg(theme::canvas_base())
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_4()
                        .child(widgets::empty_state(
                            Some(IconName::Network),
                            "No Workspace Crates Found",
                            "Open a Cargo workspace with crates to inspect dependency layers and module imports.",
                        )),
                )
                .into_any_element();
        }

        // Filter state for crate chips dock + canvas node dimming
        let sorted_crates = sorted_crate_names(&cached.crate_positions);
        let crate_query = self.visualizer_crate_filter_query.as_str();
        let trimmed_crate_query = crate_query.trim().to_string();
        let has_crate_query = !trimmed_crate_query.is_empty();
        let only_modified = self.visualizer_crates_only_modified;
        let has_crate_filter = has_crate_query || only_modified;
        let visible_crates = filter_crate_names(
            &sorted_crates,
            crate_query,
            only_modified,
            &cached.direct_modified_crates,
            &cached.downstream_impacted_crates,
        );
        let visible_set: HashSet<String> = visible_crates.iter().cloned().collect();

        let crate_filter_bar = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_4()
            .py_1p5()
            .border_b_1()
            .border_color(theme::hairline_border())
            .bg(theme::glass_card().opacity(0.35))
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(140.0))
                    .items_center()
                    .gap_1p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::Search)
                            .xsmall()
                            .text_color(theme::text_muted()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.visualizer_crate_filter_input).xsmall().w_full()),
                    )
                    .when(has_crate_query, |row| {
                        row.child(
                            widgets::chip_button("vis-crate-filter-clear")
                                .px_1p5()
                                .py_0p5()
                                .tooltip(|window, cx| {
                                    Tooltip::new("Clear crate filter").build(window, cx)
                                })
                                .child(Icon::new(IconName::Close).xsmall())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.visualizer_crate_filter_input
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.visualizer_crate_filter_query.clear();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        widgets::filter_pill("vis-crates-only-modified", only_modified)
                            .tooltip(|window, cx| {
                                Tooltip::new(
                                    "Show only direct modified or downstream impacted crates",
                                )
                                .build(window, cx)
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .when(only_modified, |d| {
                                        d.child(Icon::new(IconName::Check).xsmall())
                                    })
                                    .child("Modified / Impacted"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.visualizer_crates_only_modified =
                                    !this.visualizer_crates_only_modified;
                                cx.notify();
                            })),
                    )
                    .when(has_crate_filter, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!("{}/{}", visible_crates.len(), sorted_crates.len())),
                        )
                    }),
            );

        // Canvas element with Bezier dependency curves and dynamically scaled layers
        let edges_list = cached.topology.edges.clone();
        let norm_coords = compute_normalized_crate_coords(&cached.crate_positions);
        let norm_coords_for_paint = norm_coords.clone();
        let sel_crate = selected_crate.clone();
        let direct_mod = cached.direct_modified_crates.clone();
        let downstream_imp = cached.downstream_impacted_crates.clone();
        let visible_set_for_paint = visible_set.clone();

        let canvas_elem = canvas(
            move |bounds, _, _| bounds,
            move |bounds, _, window, _cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let origin_x = f32::from(bounds.origin.x);
                let origin_y = f32::from(bounds.origin.y);

                let project_uv = |u: f32, v: f32| -> (f32, f32) {
                    (origin_x + w * u, origin_y + h * v)
                };

                // Draw Bezier edges
                for edge in &edges_list {
                    if edge.relation == "depends_on" {
                        if let (Some(&(u1, v1)), Some(&(u2, v2))) = (
                            norm_coords_for_paint.get(&edge.source_id),
                            norm_coords_for_paint.get(&edge.target_id),
                        ) {
                            let (sx1, sy1) = project_uv(u1, v1);
                            let (sx2, sy2) = project_uv(u2, v2);

                            let mut builder = PathBuilder::stroke(px(1.75));
                            builder.move_to(point(px(sx1), px(sy1)));
                            let mid_y = (sy1 + sy2) * 0.5;
                            builder.cubic_bezier_to(
                                point(px(sx2), px(sy2)),
                                point(px(sx1), px(mid_y)),
                                point(px(sx2), px(mid_y)),
                            );

                            if let Ok(path) = builder.build() {
                                let is_sel_edge = sel_crate.as_deref() == Some(edge.source_id.as_str())
                                    || sel_crate.as_deref() == Some(edge.target_id.as_str());
                                let edge_matches = !has_crate_filter
                                    || visible_set_for_paint.contains(&edge.source_id)
                                    || visible_set_for_paint.contains(&edge.target_id);
                                let base_edge_color = if is_sel_edge {
                                    palette.dep_edge_selected
                                } else if direct_mod.contains(&edge.target_id) {
                                    palette.dep_edge_modified
                                } else if downstream_imp.contains(&edge.source_id) {
                                    palette.dep_edge_impacted
                                } else {
                                    palette.dep_edge_neutral
                                };
                                let edge_color = if edge_matches {
                                    base_edge_color
                                } else {
                                    base_edge_color.opacity(0.22)
                                };
                                window.paint_path(path, edge_color);
                            }
                        }
                    }
                }
            },
        )
        .size_full();

        // Positioned interactive crate node cards with package name, layer badge, and dependency count
        let node_cards = sorted_crates.iter().filter_map(|c_name| {
            let (u, v) = norm_coords.get(c_name).copied()?;
            let layer_ix = cached.crate_layers.get(c_name).copied().unwrap_or(0);
            let layer_color = palette.layer_color(layer_ix);
            let dep_count = cached
                .topology
                .edges
                .iter()
                .filter(|e| e.relation == "depends_on" && e.source_id == *c_name)
                .count();
            let rdep_count = cached
                .topology
                .edges
                .iter()
                .filter(|e| e.relation == "depends_on" && e.target_id == *c_name)
                .count();
            let is_sel = selected_crate.as_deref() == Some(c_name.as_str());
            let is_direct = cached.direct_modified_crates.contains(c_name);
            let is_impacted = cached.downstream_impacted_crates.contains(c_name);
            let is_match = !has_crate_filter || visible_set.contains(c_name);

            let card_bg: Hsla = if is_sel {
                theme::bg_elevated().into()
            } else if is_direct {
                theme::warning().opacity(0.18).into()
            } else if is_impacted {
                theme::info().opacity(0.18).into()
            } else {
                theme::glass_card()
            };

            let border_col: Hsla = if is_sel {
                theme::accent().into()
            } else if is_direct {
                theme::warning().opacity(0.55).into()
            } else if is_impacted {
                theme::info().opacity(0.55).into()
            } else {
                theme::hairline_border()
            };

            let card_tip = crate_tooltip_text(
                c_name,
                layer_ix,
                dep_count,
                rdep_count,
                is_direct,
                is_impacted,
            );
            let click_name = c_name.clone();
            Some(
                v_flex()
                    .id(SharedString::from(format!("crate-node-card-{}", c_name)))
                    .absolute()
                    .left(gpui::relative(u))
                    .top(gpui::relative(v))
                    .ml(px(-card_w * 0.5))
                    .mt(px(-26.0))
                    .w(px(card_w))
                    .h(px(52.0))
                    .px_2p5()
                    .py_1p5()
                    .justify_between()
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(card_bg)
                    .border_1()
                    .border_color(border_col)
                    .when(!is_match, |card| card.opacity(0.28))
                    .hover(|s| s.border_color(theme::accent()))
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(card_tip.clone())).build(window, cx)
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(if is_sel { theme::accent() } else { theme::text() })
                                    .truncate()
                                    .child(c_name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(layer_color.opacity(if palette.is_dark { 0.16 } else { 0.14 }))
                                    .border_1()
                                    .border_color(layer_color.opacity(0.35))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(layer_color)
                                    .child(format!("L{}", layer_ix)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .truncate()
                                    .child(format!("{} deps · {} rdeps", dep_count, rdep_count)),
                            )
                            .when(is_direct, |row| {
                                row.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_1()
                                        .text_color(theme::warning())
                                        .child(div().size_1p5().rounded_full().bg(theme::warning()))
                                        .child("mod"),
                                )
                            })
                            .when(!is_direct && is_impacted, |row| {
                                row.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_1()
                                        .text_color(theme::info())
                                        .child(div().size_1p5().rounded_full().bg(theme::info()))
                                        .child("imp"),
                                )
                            }),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_selected_crate = Some(click_name.clone());
                        cx.notify();
                    })),
            )
        });

        let canvas_container = div()
            .id("crates-canvas-container")
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| {
                    if this.visualizer_selected_crate.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(canvas_elem)
            .children(node_cards);

        // Crate Chips Dock (top-anchored below filter bar, alphabetically sorted, flush edge-to-edge)
        let dock_is_empty = visible_crates.is_empty();
        let crate_chips_dock = div()
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(theme::glass_card().opacity(0.35))
            .child(
                div()
                    .id("crates-dock-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.crates_dock_scroll)
                    .pr_2()
                    .child(
                        h_flex()
                            .id("crates-dock")
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .px_3()
                            .py_2()
                            .gap_1p5()
                            .when(dock_is_empty, |dock| {
                                dock.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child("No matching crates."),
                                )
                            })
                            .children(visible_crates.into_iter().map(|name| {
                let is_sel = selected_crate.as_deref() == Some(&name);
                let is_direct = cached.direct_modified_crates.contains(&name);
                let is_impacted = cached.downstream_impacted_crates.contains(&name);
                let layer_ix = cached.crate_layers.get(&name).copied().unwrap_or(0);
                let dep_count = cached
                    .topology
                    .edges
                    .iter()
                    .filter(|e| e.relation == "depends_on" && e.source_id == name)
                    .count();
                let rdep_count = cached
                    .topology
                    .edges
                    .iter()
                    .filter(|e| e.relation == "depends_on" && e.target_id == name)
                    .count();

                let chip_bg: Hsla = if is_sel {
                    theme::accent_soft().into()
                } else if is_direct {
                    theme::warning().opacity(0.15).into()
                } else if is_impacted {
                    theme::info().opacity(0.15).into()
                } else {
                    theme::bg_elevated().into()
                };

                let chip_tip = crate_tooltip_text(
                    &name,
                    layer_ix,
                    dep_count,
                    rdep_count,
                    is_direct,
                    is_impacted,
                );

                h_flex()
                    .id(SharedString::from(format!("crate-chip-{}", name)))
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(chip_bg)
                    .border_1()
                    .border_color(if is_sel { theme::accent().into() } else { theme::hairline_border() })
                    .hover(|s| s.border_color(theme::accent()).bg(theme::surface_hover()))
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(chip_tip.clone())).build(window, cx)
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if is_sel { theme::text() } else { theme::text_secondary() })
                            .child(name.clone()),
                    )
                    .when(is_direct, |chip| {
                        chip.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::warning().opacity(0.2))
                                .text_xs()
                                .text_color(theme::warning())
                                .child("modified"),
                        )
                    })
                    .when(is_impacted, |chip| {
                        chip.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::info().opacity(0.2))
                                .text_xs()
                                .text_color(theme::info())
                                .child("impacted"),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_selected_crate = Some(name.clone());
                        cx.notify();
                    }))
            }))
                    ),
            )
            .vertical_scrollbar(&self.crates_dock_scroll);

        // Selected Crate & Intra-Crate Module Drill-Down Inspector Dock (full-width bottom dock)
        let crate_inspector = selected_crate.as_ref().map(|c_name| {
            let layer_ix = cached.crate_layers.get(c_name).copied().unwrap_or(0);
            let layer_color = palette.layer_color(layer_ix);
            let (deps, dependents) = sorted_crate_edges(&cached.topology.edges, c_name);

            let crate_rel_dir = cached
                .topology
                .nodes
                .iter()
                .find_map(|n| match n {
                    hadron_forge::topology::TopologyNode::Crate { name, path } if name == c_name => {
                        Some(path.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| format!("crates/{}", c_name));

            let module_prefix = format!("{}/", crate_rel_dir);
            let mut modules: Vec<&hadron_forge::topology::CrateModuleNode> = cached.topology.crate_modules.iter()
                .filter(|m| m.rel_path.starts_with(&module_prefix))
                .collect();
            modules.sort_by(|a, b| a.name.cmp(&b.name));

            let deps_chips: Vec<gpui::AnyElement> = deps
                .into_iter()
                .map(|dep_name| {
                    let tip = format!("Inspect dependency crate {dep_name}");
                    widgets::chip_button(SharedString::from(format!("dep-{}", dep_name)))
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                        })
                        .child(dep_name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.visualizer_selected_crate = Some(dep_name.clone());
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .collect();

            let dependents_chips: Vec<gpui::AnyElement> = dependents
                .into_iter()
                .map(|dep_name| {
                    let tip = format!("Inspect dependent crate {dep_name}");
                    widgets::chip_button(SharedString::from(format!("dependent-{}", dep_name)))
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                        })
                        .child(dep_name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.visualizer_selected_crate = Some(dep_name.clone());
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .collect();

            div()
                .relative()
                .size_full()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .bg(theme::glass_card())
                .border_t_1()
                .border_color(theme::hairline_border())
                .child(
                    v_flex()
                        .id("crate-inspector-drawer")
                        .size_full()
                        .min_w_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.crate_inspector_scroll)
                        .p_3()
                        .pr_4()
                        .gap_2()
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .gap_2()
                                .justify_between()
                                .items_center()
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::accent())
                                                .child(c_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px_2()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(layer_color.opacity(if palette.is_dark { 0.16 } else { 0.14 }))
                                                .border_1()
                                                .border_color(layer_color.opacity(0.35))
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(layer_color)
                                                .child(format!("Layer L{}", layer_ix)),
                                        ),
                                )
                                .child({
                                    let copy_payload =
                                        crate_copy_path_payload(c_name, &crate_rel_dir);
                                    h_flex()
                                        .min_w_0()
                                        .gap_1p5()
                                        .items_center()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(crate_rel_dir),
                                        )
                                        .when_some(copy_payload, |row, (copy_path, toast_msg)| {
                                            row.child(
                                                widgets::chip_button("copy-crate-path")
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new("Copy relative crate path")
                                                            .build(window, cx)
                                                    })
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        crate::sys::copy_to_system_clipboard(
                                                            &copy_path,
                                                        );
                                                        cx.write_to_clipboard(
                                                            gpui::ClipboardItem::new_string(
                                                                copy_path.clone(),
                                                            ),
                                                        );
                                                        this.show_toast(
                                                            ToastKind::Success,
                                                            toast_msg.clone(),
                                                            Some(2),
                                                            cx,
                                                        );
                                                    }))
                                                    .child(Icon::new(IconName::Copy).xsmall())
                                                    .child("Copy Path"),
                                            )
                                        })
                                        .child(
                                            widgets::chip_button("close-crate-inspector")
                                                .tooltip(|window, cx| {
                                                    Tooltip::new("Close crate inspector").build(window, cx)
                                                })
                                                .child(Icon::new(IconName::Close).xsmall())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.visualizer_selected_crate = None;
                                                    cx.notify();
                                                })),
                                        )
                                }),
                        )
                        .child(crate_inspector_links_row(deps_chips, dependents_chips))
                        .when(!modules.is_empty(), |this| {
                            this.child(
                                v_flex()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::text_secondary())
                                            .child("Intra-Crate Module Structure:"),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .min_w_0()
                                            .gap_1p5()
                                            .children(modules.iter().map(|m| {
                                                div()
                                                    .px_2()
                                                    .py_1()
                                                    .rounded_md()
                                                    .bg(theme::bg_elevated())
                                                    .border_1()
                                                    .border_color(theme::hairline_border())
                                                    .text_xs()
                                                    .text_color(theme::text())
                                                    .child(format!("{} ({} imports)", m.name, m.imports.len()))
                                            })),
                                    ),
                            )
                        }),
                )
                .vertical_scrollbar(&self.crate_inspector_scroll)
                .into_any_element()
        });

        let resizable_body = self.visualizer_v_split(
            "crates-deps-v-split",
            Some((
                "crates-dock-splitter",
                VisualizerSplitSlot::CratesDock,
                crate_chips_dock.into_any_element(),
            )),
            140.0,
            canvas_container.into_any_element(),
            crate_inspector
                .into_iter()
                .map(|el| ("crates-inspector-splitter", VisualizerSplitSlot::CratesInspector, el))
                .collect(),
            cx,
        );

        v_flex()
            .id("crates-modules-container")
            .size_full()
            .bg(theme::canvas_base())
            .child(header)
            .child(crate_filter_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(resizable_body),
            )
            .into_any_element()
    }

    /// Primary visualizer entrypoint dispatching across the 4 visualizer modes.
    pub(super) fn visualizer_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        match self.visualizer_mode {
            VisualizerMode::Swarm3D => self.swarm_3d_view(cx).into_any_element(),
            VisualizerMode::CratesAndModules => self.crates_and_modules_view(cx).into_any_element(),
            VisualizerMode::Features => self.features_graph_view(cx).into_any_element(),
            VisualizerMode::NucleusGraph => self.nucleus_graph_view(cx).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point3d_spherical_conversion() {
        let p_north = Point3D::from_spherical(100.0, PI / 2.0, 0.0);
        assert!((p_north.y - 100.0).abs() < 1e-3);
        assert!(p_north.x.abs() < 1e-3);
        assert!(p_north.z.abs() < 1e-3);

        let p_equator = Point3D::from_spherical(100.0, 0.0, 0.0);
        assert!((p_equator.x - 100.0).abs() < 1e-3);
        assert!(p_equator.y.abs() < 1e-3);
        assert!(p_equator.z.abs() < 1e-3);
    }

    #[test]
    fn point3d_rotation_preserves_radius() {
        let p = Point3D::new(50.0, 30.0, 40.0);
        let orig_dist = (p.x * p.x + p.y * p.y + p.z * p.z).sqrt();

        let rotated = p.rotate(0.75, -0.4);
        let rot_dist = (rotated.x * rotated.x + rotated.y * rotated.y + rotated.z * rotated.z).sqrt();

        assert!((orig_dist - rot_dist).abs() < 1e-3, "Rotation must preserve Euclidean radius");
    }

    #[test]
    fn rotation3d_matches_point3d_rotate() {
        let test_points = [
            Point3D::new(50.0, 30.0, 40.0),
            Point3D::new(-120.0, 80.0, -35.0),
            Point3D::new(0.0, 100.0, 0.0),
            Point3D::new(10.0, -20.0, 70.0),
        ];
        let angles = [(0.0, 0.0), (0.75, -0.4), (1.2, 0.8), (-0.9, -1.1), (PI, -PI / 3.0)];

        for &(yaw, pitch) in &angles {
            let rot = Rotation3D::new(yaw, pitch);
            for &p in &test_points {
                let p_rot = p.rotate(yaw, pitch);
                let p_mat = rot.transform(p);
                assert!(
                    (p_rot.x - p_mat.x).abs() < 1e-4
                        && (p_rot.y - p_mat.y).abs() < 1e-4
                        && (p_rot.z - p_mat.z).abs() < 1e-4,
                    "Rotation3D::transform must match Point3D::rotate exactly for yaw={yaw}, pitch={pitch}"
                );
            }
        }
    }

    #[test]
    fn point3d_rotate_z_preserves_radius() {
        let p = Point3D::new(40.0, -20.0, 30.0);
        let orig_dist = (p.x * p.x + p.y * p.y + p.z * p.z).sqrt();

        let rotated = p.rotate_z(0.65);
        let rot_dist = (rotated.x * rotated.x + rotated.y * rotated.y + rotated.z * rotated.z).sqrt();

        assert!((orig_dist - rot_dist).abs() < 1e-3, "Roll rotation around Z must preserve Euclidean radius");
    }

    #[test]
    fn point3d_perspective_projection_scales_with_depth() {
        let p_front = Point3D::new(10.0, 20.0, 50.0);
        let p_back = Point3D::new(10.0, 20.0, -50.0);

        let (_, _, _, scale_front) = p_front.project(200.0, 200.0, 400.0);
        let (_, _, _, scale_back) = p_back.project(200.0, 200.0, 400.0);

        assert!(scale_front > scale_back, "Front point must have larger perspective scale than back point");
    }

    #[test]
    fn point3d_dist_sq_matches_euclidean() {
        let p1 = Point3D::new(0.0, 0.0, 0.0);
        let p2 = Point3D::new(3.0, 4.0, 0.0);
        assert!((p1.dist_sq(&p2) - 25.0).abs() < 1e-4);
    }

    #[test]
    fn precomputed_lattice_topology_invariants() {
        assert_eq!(LATTICE_UNIT_NODES.len(), 64);
        assert!(!LATTICE_STATIC_EDGES.is_empty());
        // Verify all edge indices are valid
        for &(i, j) in LATTICE_STATIC_EDGES.iter() {
            assert!(i < 64 && j < 64);
            assert!(i < j);
            let dist_sq = LATTICE_UNIT_NODES[i].dist_sq(&LATTICE_UNIT_NODES[j]);
            assert!(dist_sq < 0.44 * 0.44 + 1e-5);
        }
    }

    #[test]
    fn focus_angles_rotates_to_front_hemisphere() {
        let test_cases = [
            (0.0f32, 0.0f32),
            (0.5, 1.2),
            (-0.4, 2.8),
            (1.12, 0.0), // Orchestrator apex
            (-0.75, 4.5),
            (0.3, 5.8),
            (-1.2, 3.14),
        ];

        for (theta, phi) in test_cases {
            let (yaw, pitch) = focus_angles_for_spherical(theta, phi);
            let p = Point3D::from_spherical(100.0, theta, phi);
            let rot_p = Rotation3D::new(yaw, pitch).transform(p);

            assert!(
                rot_p.z > 0.0,
                "Point rotated by focus_angles_for_spherical must be in front hemisphere (z > 0), got z={}",
                rot_p.z
            );
            assert!(
                rot_p.x.abs() < 1e-2,
                "Point rotated by focus_angles_for_spherical must be centered on X, got x={}",
                rot_p.x
            );
            assert!(
                rot_p.y.abs() < 1e-2,
                "Point rotated by focus_angles_for_spherical must be centered on Y, got y={}",
                rot_p.y
            );
        }
    }

    #[test]
    fn phase_halo_color_selection() {
        assert_eq!(
            phase_halo_color(Some(hadron_lattice::live::Doing::Thinking)),
            theme::halo_reasoning()
        );
        assert_eq!(
            phase_halo_color(Some(hadron_lattice::live::Doing::Working)),
            theme::success().into()
        );
        assert_eq!(
            phase_halo_color(Some(hadron_lattice::live::Doing::Planning)),
            theme::halo_reasoning()
        );
        assert_eq!(
            phase_halo_color(Some(hadron_lattice::live::Doing::Speaking)),
            theme::warning().into()
        );
        assert_eq!(
            phase_halo_color(Some(hadron_lattice::live::Doing::Gating)),
            theme::info().into()
        );
        assert_eq!(phase_halo_color(None), theme::success().into());
    }

    #[test]
    fn dual_shell_topology_radius_scaling() {
        let base_radius = 160.0;
        let inner_r = base_radius * 1.0;
        let outer_r = base_radius * 1.28;

        let p_inner = Point3D::from_spherical(inner_r, 0.5, 1.0);
        let p_outer = Point3D::from_spherical(outer_r, 0.5, 1.0);

        let dist_inner = (p_inner.x * p_inner.x + p_inner.y * p_inner.y + p_inner.z * p_inner.z).sqrt();
        let dist_outer = (p_outer.x * p_outer.x + p_outer.y * p_outer.y + p_outer.z * p_outer.z).sqrt();

        assert!((dist_inner - 160.0).abs() < 1e-3);
        assert!((dist_outer - 204.8).abs() < 1e-3);
        assert!(dist_outer > dist_inner);
    }

    #[test]
    fn normalized_crate_coords_spreads_layers_cleanly() {
        let mut raw = HashMap::new();
        raw.insert("hadron-lattice".to_string(), (400.0, 100.0));
        raw.insert("hadron-forge".to_string(), (290.0, 230.0));
        raw.insert("hadron-gatekeeper".to_string(), (510.0, 230.0));
        raw.insert("hadron".to_string(), (400.0, 490.0));

        let coords = compute_normalized_crate_coords(&raw);
        assert_eq!(coords.len(), 4);

        let (u_lattice, v_lattice) = coords["hadron-lattice"];
        let (u_forge, v_forge) = coords["hadron-forge"];
        let (u_gatekeeper, v_gatekeeper) = coords["hadron-gatekeeper"];
        let (u_hadron, v_hadron) = coords["hadron"];

        assert!((u_lattice - 0.5).abs() < 1e-3);
        assert!((u_hadron - 0.5).abs() < 1e-3);
        assert!(u_forge < u_gatekeeper);
        assert!((v_forge - v_gatekeeper).abs() < 1e-3);
        assert!(v_lattice < v_forge && v_forge < v_hadron);
    }

    #[test]
    fn visualizer_graphs_disk_cache_roundtrip_and_fingerprint_invalidation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // Setup minimal workspace + .hadron/nucleus
        let crate_src = root.join("crates/alpha/src");
        let notes_dir = root.join(".hadron/nucleus/notes");
        std::fs::create_dir_all(&crate_src).unwrap();
        std::fs::create_dir_all(&notes_dir).unwrap();

        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/alpha\"]\n",
        )
        .unwrap();
        std::fs::write(
            root.join("crates/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(crate_src.join("lib.rs"), "pub mod sub;\n").unwrap();

        std::fs::write(
            root.join(".hadron/nucleus/index.md"),
            "- [note-a](notes/note-a.md) — First note\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".hadron/nucleus/features.md"),
            "| Feature | Description | Status | Entrypoint Files |\n|---|---|---|---|\n| **Alpha** | Alpha feature | Active | `crates/alpha/src/lib.rs` |\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("note-a.md"),
            "---\nname: note-a\ndescription: First note\n---\nHello world.\n",
        )
        .unwrap();

        let crate_fp_1 = compute_crate_graph_fingerprint(root);
        let nucleus_fp_1 = compute_nucleus_graph_fingerprint(root);
        let feature_fp_1 = compute_features_fingerprint(root);
        assert_eq!(crate_fp_1, compute_crate_graph_fingerprint(root));
        assert_eq!(nucleus_fp_1, compute_nucleus_graph_fingerprint(root));
        assert_eq!(feature_fp_1, compute_features_fingerprint(root));

        // Initial revalidate populates .hadron/cache/visualizer_graphs.json
        let mut cache = VisualizerGraphsDiskCache::load(root);
        let (cg_1_opt, ng_1_opt, fg_1_opt) = cache.revalidate(root, false, false, false);
        let cg_1 = cg_1_opt.expect("cold cache must build crate graph");
        let ng_1 = ng_1_opt.expect("cold cache must build nucleus graph");
        let fg_1 = fg_1_opt.expect("cold cache must build feature graph");
        assert_eq!(fg_1.nodes.len(), 1);
        assert!(VisualizerGraphsDiskCache::cache_path(root).is_file());

        // Second revalidate with unchanged files is a pure cache hit (returns None, None, None)
        let mut disk = VisualizerGraphsDiskCache::load(root);
        assert_eq!(disk.schema_version, VISUALIZER_GRAPHS_SCHEMA_VERSION);
        assert_eq!(disk.crate_fingerprint, Some(crate_fp_1));
        assert_eq!(disk.nucleus_fingerprint, Some(nucleus_fp_1));
        assert_eq!(disk.feature_fingerprint, Some(feature_fp_1));
        assert_eq!(disk.crate_graph.as_ref(), Some(&cg_1));
        assert_eq!(disk.nucleus_graph.as_ref(), Some(&ng_1));
        assert_eq!(disk.feature_graph.as_ref(), Some(&fg_1));
        let (hit_cg, hit_ng, hit_fg) = disk.revalidate(root, false, false, false);
        assert!(hit_cg.is_none(), "unchanged crate graph should not rebuild");
        assert!(hit_ng.is_none(), "unchanged nucleus graph should not rebuild");
        assert!(hit_fg.is_none(), "unchanged feature graph should not rebuild");

        // Mutating a note invalidates only the nucleus fingerprint and rebuilds only Nucleus Graph
        std::fs::write(
            notes_dir.join("note-b.md"),
            "---\nname: note-b\ndescription: Second note\n---\nLinks to [[note-a]].\n",
        )
        .unwrap();
        let nucleus_fp_2 = compute_nucleus_graph_fingerprint(root);
        assert_ne!(nucleus_fp_1, nucleus_fp_2);
        assert_eq!(crate_fp_1, compute_crate_graph_fingerprint(root));
        assert_eq!(feature_fp_1, compute_features_fingerprint(root));

        let (rebuilt_cg, rebuilt_ng, rebuilt_fg) = disk.revalidate(root, false, false, false);
        assert!(rebuilt_cg.is_none(), "crate graph should stay cached when only notes change");
        assert!(rebuilt_fg.is_none(), "feature graph should stay cached when only notes change");
        let ng_2 = rebuilt_ng.expect("nucleus graph must rebuild when a note is added");
        assert_eq!(ng_2.nodes.len(), 2);
        let disk_after_note = VisualizerGraphsDiskCache::load(root);
        assert_eq!(disk_after_note.nucleus_fingerprint, Some(nucleus_fp_2));
        assert_eq!(disk_after_note.crate_fingerprint, Some(crate_fp_1));
        assert_eq!(disk_after_note.feature_fingerprint, Some(feature_fp_1));

        // Mutating invariants/always.md also invalidates the nucleus fingerprint
        let inv_dir = root.join(".hadron/nucleus/invariants");
        std::fs::create_dir_all(&inv_dir).unwrap();
        std::fs::write(
            inv_dir.join("always.md"),
            "- Constraint → `notes/note-b.md`\n",
        )
        .unwrap();
        let nucleus_fp_3 = compute_nucleus_graph_fingerprint(root);
        assert_ne!(nucleus_fp_2, nucleus_fp_3);

        // Mutating a crate source file invalidates only the crate fingerprint and rebuilds only Crate Graph
        let mut disk_inv = VisualizerGraphsDiskCache::load(root);
        let (_, rebuilt_ng_inv, rebuilt_fg_inv) = disk_inv.revalidate(root, false, false, false);
        assert!(rebuilt_ng_inv.is_some(), "nucleus graph must rebuild when invariants/always.md changes");
        assert!(rebuilt_fg_inv.is_none(), "feature graph should stay cached when invariants change");
        std::fs::write(crate_src.join("extra.rs"), "use crate::sub;\n").unwrap();
        let crate_fp_2 = compute_crate_graph_fingerprint(root);
        assert_ne!(crate_fp_1, crate_fp_2);

        let mut disk_2 = VisualizerGraphsDiskCache::load(root);
        let (rebuilt_cg_2, rebuilt_ng_2, rebuilt_fg_2) =
            disk_2.revalidate(root, false, false, false);
        assert!(rebuilt_ng_2.is_none(), "nucleus graph should stay cached when only crate src changes");
        assert!(rebuilt_fg_2.is_none(), "feature graph should stay cached when only crate src changes");
        let cg_2 = rebuilt_cg_2.expect("crate graph must rebuild when src changes");
        assert_eq!(cg_2.topology.crate_modules.len(), 2);
        let disk_after_crate = VisualizerGraphsDiskCache::load(root);
        assert_eq!(disk_after_crate.crate_fingerprint, Some(crate_fp_2));

        // Mutating features.md invalidates feature graph (and nucleus graph) without rebuilding crate graph,
        // and CachedFeatureGraph::build_and_save persists updates directly to disk.
        std::fs::write(
            root.join(".hadron/nucleus/features.md"),
            "| Feature | Description | Status | Entrypoint Files |\n|---|---|---|---|\n| **Alpha** | Alpha feature | Active | `crates/alpha/src/lib.rs` |\n| **Beta** | Beta feature | Active | `crates/alpha/src/extra.rs` |\n",
        )
        .unwrap();
        let feature_fp_2 = compute_features_fingerprint(root);
        assert_ne!(feature_fp_1, feature_fp_2);
        let mut disk_3 = VisualizerGraphsDiskCache::load(root);
        let (rebuilt_cg_3, _, rebuilt_fg_3) = disk_3.revalidate(root, false, false, false);
        assert!(rebuilt_cg_3.is_none(), "crate graph must stay cached when features.md changes");
        let fg_2 = rebuilt_fg_3.expect("feature graph must rebuild when features.md changes");
        assert_eq!(fg_2.nodes.len(), 2);
        assert_eq!(
            VisualizerGraphsDiskCache::load(root).feature_fingerprint,
            Some(feature_fp_2)
        );

        let _ = CachedFeatureGraph::build_and_save(root);
    }

    #[test]
    fn warm_visualizer_graphs_and_refresh_feature_graph_use_disk_cache() {
        let src = include_str!("visualizer.rs");
        let prod = src
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or(src);

        let warm_fn = prod
            .split("pub(crate) fn warm_visualizer_graphs(")
            .nth(1)
            .and_then(|s| s.split("pub(crate) fn refresh_feature_graph(").next())
            .expect("warm_visualizer_graphs must exist in production code");
        assert!(
            warm_fn.contains("self.cached_feature_graph.borrow().is_none()"),
            "warm_visualizer_graphs must include cached_feature_graph in need_hydration"
        );
        assert!(
            warm_fn.contains("disk_cache.feature_graph.clone()")
                && warm_fn.contains("chamber.cached_features_fingerprint = fp;"),
            "Phase 1 must hydrate cached_feature_graph and cached_features_fingerprint from disk cache"
        );
        assert!(
            warm_fn.contains("disk_cache.revalidate(") && warm_fn.contains("!had_feature_in_mem"),
            "Phase 2 must revalidate feature graph via VisualizerGraphsDiskCache::revalidate"
        );

        let refresh_fn = prod
            .split("pub(crate) fn refresh_feature_graph(")
            .nth(1)
            .and_then(|s| s.split("pub(crate) fn refresh_nucleus_graph(").next())
            .expect("refresh_feature_graph must exist in production code");
        assert!(
            refresh_fn.contains("CachedFeatureGraph::build_and_save("),
            "refresh_feature_graph must persist updates via CachedFeatureGraph::build_and_save"
        );
    }

    #[test]
    fn swarm_canvas_palette_adapts_to_dark_and_daylight_polarity() {
        let _guard = theme::lock_obsidian_theme();

        theme::set_active_preset(crate::config::ThemePreset::Obsidian);
        let dark = SwarmCanvasPalette::for_theme();
        assert!(dark.is_dark);
        assert!(dark.star_sparkle.a > 0.0);
        assert!(dark.core_center.a > 0.0);
        assert!(dark.lattice_node_front.a > 0.5);
        assert!(dark.node_specular.a > 0.5);
        assert_ne!(dark.layer_color(0), dark.layer_color(1));
        assert_eq!(dark.layer_color(0), dark.layer_color(8));

        theme::set_active_preset(crate::config::ThemePreset::Oled);
        let oled = SwarmCanvasPalette::for_theme();
        assert!(oled.is_dark);
        assert_eq!(oled.node_rim, theme::canvas_base());
        assert!(oled.lattice_back.a >= 0.10);

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        let light = SwarmCanvasPalette::for_theme();
        assert!(!light.is_dark);
        let ink: Hsla = theme::text().into();
        // Luminous highlights on Daylight Paper must not paint dark #1f2328 text ink.
        assert_ne!(light.star_sparkle, ink);
        assert_ne!(light.core_center, ink);
        assert_ne!(light.lattice_node_front, ink);
        assert_ne!(light.photon_core, ink);
        assert_ne!(light.node_specular, ink);
        // Nebula Layer A must remain distinct from bg_surface_raised on Daylight Paper.
        assert_ne!(light.core_nebula, Hsla::from(theme::bg_surface_raised()).opacity(light.core_nebula.a));
        assert!(light.lattice_front.a >= 0.24);
        assert!(light.latitude_ring.a >= 0.20);
        assert!(light.dep_edge_neutral.a >= 0.50);
        assert_eq!(light.layer_color(0), theme::diagram_palette()[0].into());
        assert_ne!(light.label_bg, light.label_text);
        assert_ne!(dark.label_bg, dark.label_text);
        assert!(light.selection_reticle_ring.a > 0.85);
        assert!(light.hover_reticle.a > 0.80);
        assert!(dark.selection_reticle_ring.a > 0.85);
        assert!(dark.hover_reticle.a > 0.80);

        // Source-level SSOT & glyph guards for visualizer.rs.
        let src = include_str!("visualizer.rs");
        assert!(src.contains("widgets::capsule_tab_bar("));
        assert!(src.contains("widgets::capsule_tab_pill("));
        assert!(src.contains("widgets::chip_button("));
        assert!(src.contains("widgets::empty_state("));
        assert!(src.contains("IconName::Close"));
        assert!(!src.contains(concat!("0xff", "ffff")));
        assert!(!src.contains('\u{26A1}'), "raw lightning glyph must be replaced");
        assert!(!src.contains('\u{25CF}'), "raw filled-circle glyph must be replaced");
        assert!(!src.contains('\u{25CB}'), "raw open-circle glyph must be replaced");
        assert!(!src.contains('\u{2715}'), "raw multiplication-x glyph must be replaced");
        let prod_src = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            !prod_src.contains(concat!("theme::tab_bar", "_bg(")),
            "visualizer.rs must use bg_elevated/glass_card/accent_soft instead of tab_bar_bg"
        );
    }

    #[test]
    fn sorted_crate_names_orders_deterministically_and_formats_tooltips() {
        let mut positions = HashMap::new();
        positions.insert("zeta".to_string(), (1.0, 1.0));
        positions.insert("alpha".to_string(), (2.0, 2.0));
        positions.insert("hadron-lattice".to_string(), (3.0, 3.0));
        assert_eq!(
            sorted_crate_names(&positions),
            vec![
                "alpha".to_string(),
                "hadron-lattice".to_string(),
                "zeta".to_string(),
            ]
        );

        let edges = vec![
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron-gluon".to_string(),
                target_id: "hadron-lattice".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron-gluon".to_string(),
                target_id: "hadron-forge".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron-gluon".to_string(),
                target_id: "hadron-forge".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron".to_string(),
                target_id: "hadron-gluon".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "ignored".to_string(),
                target_id: "hadron-gluon".to_string(),
                relation: "mentions".to_string(),
            },
        ];
        let (deps, dependents) = sorted_crate_edges(&edges, "hadron-gluon");
        assert_eq!(deps, vec!["hadron-forge".to_string(), "hadron-lattice".to_string()]);
        assert_eq!(dependents, vec!["hadron".to_string()]);

        assert_eq!(crate_node_card_width(0.0), 168.0);
        assert_eq!(crate_node_card_width(360.0), 112.0);
        assert_eq!(crate_node_card_width(640.0), 168.0);

        let tip = crate_tooltip_text("hadron-chamber", 2, 4, 1, true, false);
        assert!(tip.contains("hadron-chamber") && tip.contains("L2") && tip.contains("Direct Modified"));

        let q_tip = quark_chip_tooltip(
            "Antigravity",
            "acp-agy",
            "gemini",
            Some(hadron_lattice::live::Doing::Working),
            Some("cargo test"),
        );
        assert!(q_tip.contains("Antigravity (@acp-agy)") && q_tip.contains("cargo test"));

        assert!(!visualizer_mode_tooltip(VisualizerMode::Swarm3D).is_empty());
        assert!(!visualizer_mode_tooltip(VisualizerMode::CratesAndModules).is_empty());
        assert!(!visualizer_mode_tooltip(VisualizerMode::Features).is_empty());
        assert!(!visualizer_mode_tooltip(VisualizerMode::NucleusGraph).is_empty());

        let (icon, label) = phase_status_icon_and_label(true, true, Some(hadron_lattice::live::Doing::Working));
        assert!(icon.is_some());
        assert_eq!(label, "Working (Tool Execution)");
        let (idle_icon, idle_label) = phase_status_icon_and_label(false, true, None);
        assert!(idle_icon.is_none());
        assert_eq!(idle_label, "Idle · Ready");
    }

    #[test]
    fn visualizer_narrow_pane_360px_wraps_header_and_drawer_without_overflow() {
        use gpui::{Bounds, Pixels, Render, TestAppContext};
        use std::cell::Cell;
        use std::rc::Rc;

        struct NarrowVisualizerHarness {
            header_bounds: Rc<Cell<Bounds<Pixels>>>,
            links_bounds: Rc<Cell<Bounds<Pixels>>>,
            legend_bounds: Rc<Cell<Bounds<Pixels>>>,
        }

        impl Render for NarrowVisualizerHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let header_cell = self.header_bounds.clone();
                let links_cell = self.links_bounds.clone();
                let legend_cell = self.legend_bounds.clone();

                let mode_bar = widgets::capsule_tab_bar("vis-mode-bar-test").children(
                    VisualizerMode::ALL
                        .map(|m| widgets::capsule_tab_pill(format!("vis-mode-test-{}", m.index()), m == VisualizerMode::Swarm3D).child(m.label())),
                );
                let hud_summary = h_flex()
                    .flex_wrap()
                    .min_w_0()
                    .gap_2()
                    .child(div().px_2p5().py_1().text_xs().child("4 Seated"))
                    .child(div().px_2p5().py_1().text_xs().child("2 Excited"));
                let hud_controls = h_flex()
                    .flex_wrap()
                    .min_w_0()
                    .gap_1p5()
                    .child(widgets::filter_pill("test-catalogue", true).child("Catalogue"))
                    .child(widgets::chip_button("test-iso").child("Iso"))
                    .child(widgets::chip_button("test-top").child("Top"))
                    .child(widgets::chip_button("test-orch").child("Focus Orch"))
                    .child(widgets::chip_button("test-zoom-out").child(Icon::new(IconName::Minus).xsmall()))
                    .child(div().px_1p5().text_xs().child("100%"))
                    .child(widgets::chip_button("test-zoom-in").child(Icon::new(IconName::Plus).xsmall()))
                    .child(widgets::chip_button("test-spin").child("Auto-Spin: ON"))
                    .child(widgets::chip_button("test-reset").child("Reset View"));

                let deps_chips: Vec<gpui::AnyElement> = (0usize..6)
                    .map(|i| widgets::chip_button(("test-dep", i)).child(format!("hadron-crate-{i}")).into_any_element())
                    .collect();
                let rdeps_chips: Vec<gpui::AnyElement> = (0usize..4)
                    .map(|i| widgets::chip_button(("test-rdep", i)).child(format!("hadron-consumer-{i}")).into_any_element())
                    .collect();

                v_flex()
                    .w(px(360.0))
                    .h(px(640.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .min_w_0()
                            .child(swarm_3d_header_bar(mode_bar, hud_summary, hud_controls))
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        header_cell.set(bounds);
                                        bounds
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0()
                                .size_full(),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(
                                div()
                                    .relative()
                                    .size_full()
                                    .child(swarm_3d_legend_pill())
                                    .child(
                                        canvas(
                                            move |bounds, _, _| {
                                                legend_cell.set(bounds);
                                                bounds
                                            },
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .inset_0()
                                        .size_full(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .min_w_0()
                            .p_3()
                            .child(crate_inspector_links_row(deps_chips, rdeps_chips))
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        links_cell.set(bounds);
                                        bounds
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0()
                                .size_full(),
                            ),
                    )
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        let header_bounds = Rc::new(Cell::new(Bounds::default()));
        let links_bounds = Rc::new(Cell::new(Bounds::default()));
        let legend_bounds = Rc::new(Cell::new(Bounds::default()));
        let header_check = header_bounds.clone();
        let links_check = links_bounds.clone();
        let legend_check = legend_bounds.clone();

        let (_view, vcx) = cx.add_window_view(|_window, _cx| NarrowVisualizerHarness {
            header_bounds,
            links_bounds,
            legend_bounds,
        });
        vcx.refresh().expect("refresh narrow visualizer harness");

        let hb = header_check.get();
        let lb = links_check.get();
        let lg = legend_check.get();
        assert!(hb.size.width <= px(360.0), "header must not exceed 360px: {hb:?}");
        assert!(hb.size.height > px(50.0), "header should wrap cleanly onto multiple lines at 360px: {hb:?}");
        assert!(lb.size.width <= px(360.0), "links row must not exceed 360px: {lb:?}");
        assert!(lb.size.height > px(50.0), "links row with 10 chips must wrap at 360px: {lb:?}");
        assert!(lg.size.width <= px(360.0) && lg.size.height > px(0.0), "canvas legend must stay within 360px: {lg:?}");
    }

    #[test]
    fn swarm_3d_hover_hit_test_label_formatting_and_arrowhead_geometry() {
        // Front-to-back tie breaking & radius threshold
        let hits = vec![
            ("back".to_string(), 100.0, 100.0),
            ("front".to_string(), 100.0, 100.0),
            ("far".to_string(), 200.0, 200.0),
        ];
        assert_eq!(
            find_closest_hit_node(&hits, 102.0, 101.0, SWARM_3D_HIT_RADIUS_PX).as_deref(),
            Some("front")
        );
        assert_eq!(
            find_closest_hit_node(&hits, 140.0, 140.0, SWARM_3D_HIT_RADIUS_PX),
            None
        );

        // UTF-8 safe @name label formatting
        assert_eq!(format_swarm_label_tag("@@Antigravity", 14), "@Antigravity");
        assert_eq!(
            format_swarm_label_tag("αβγδεζηθικλμνξο", 6),
            "@αβγδεζ…"
        );
        let node = ProjectedQuarkNode {
            id: "cli-agy".into(),
            name: "Agy".into(),
            model: "gemini".into(),
            color: theme::accent().into(),
            is_orchestrator: true,
            is_enabled: true,
            is_excited: false,
            live_phase: None,
            live_detail: None,
            task_title: None,
            elapsed_secs: None,
            tokens: 0,
            is_seated: true,
            theta: 0.0,
            phi: 0.0,
            point_3d: Point3D { x: 0.0, y: 0.0, z: 0.0 },
            screen_x: 0.0,
            screen_y: 0.0,
            z_depth: 0.0,
            scale: 1.0,
            radius: 10.0,
        };
        assert_eq!(swarm_3d_hover_hud_tag(&node), "@Agy");

        // Delegation bezier arrowhead geometry (normal + degenerate zero-length)
        assert!(bezier_delegation_arrowhead((10.0, 10.0), (10.0, 10.0), (11.0, 11.0), 7.0, 1.0).is_none());
        let (wing_l, tip, wing_r) =
            bezier_delegation_arrowhead((40.0, 120.0), (120.0, 70.0), (200.0, 120.0), 8.0, 1.0)
                .expect("valid curve produces arrowhead");
        let tip_dist_to_target = ((tip.0 - 200.0).powi(2) + (tip.1 - 120.0).powi(2)).sqrt();
        assert!(
            tip_dist_to_target >= 8.0,
            "arrowhead tip must sit outside target node radius: {tip_dist_to_target}"
        );
        assert_ne!(wing_l, wing_r);

        // Bounded depth-ordered non-overlapping label selection
        let cands = vec![
            SwarmLabelBox { z_depth: -30.0, x: 100.0, y: 100.0, w: 60.0, h: 17.0, priority: false },
            SwarmLabelBox { z_depth: 50.0, x: 105.0, y: 102.0, w: 60.0, h: 17.0, priority: false },
            SwarmLabelBox { z_depth: 10.0, x: 220.0, y: 100.0, w: 60.0, h: 17.0, priority: true },
        ];
        let picked = select_non_overlapping_swarm_labels(&cands, MAX_SWARM_3D_LABELS);
        // node 0 overlaps front node 1 so node 0 is culled; picked is returned back-to-front (z=10 then z=50)
        assert_eq!(picked, vec![2, 1]);
    }

    #[test]
    fn crates_deps_v_resizable_panes_scroll_and_never_collapse_to_zero() {
        use gpui::{Render, ScrollHandle, TestAppContext};

        struct CratesResizableHarness {
            dock_scroll: ScrollHandle,
            inspector_scroll: ScrollHandle,
        }

        impl Render for CratesResizableHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let dock = div()
                    .relative()
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("crates-dock-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.dock_scroll)
                            .child(
                                h_flex()
                                    .id("crates-dock")
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .p_2()
                                    .gap_1p5()
                                    .children((0usize..24).map(|i| {
                                        div()
                                            .px_2p5()
                                            .py_1()
                                            .child(format!("hadron-crate-{i:02}"))
                                    })),
                            ),
                    )
                    .vertical_scrollbar(&self.dock_scroll);

                let canvas_area = div()
                    .id("crates-canvas-container")
                    .size_full()
                    .min_h_0()
                    .overflow_hidden();

                let inspector = div()
                    .relative()
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .id("crate-inspector-drawer")
                            .size_full()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.inspector_scroll)
                            .p_3()
                            .gap_2()
                            .children((0usize..16).map(|i| {
                                div().h(px(22.0)).child(format!("module-{i}"))
                            })),
                    )
                    .vertical_scrollbar(&self.inspector_scroll)
                    .into_any_element();

                div()
                    .w(px(360.0))
                    .h(px(640.0))
                    .overflow_hidden()
                    .child(crates_deps_resizable_body(
                        dock,
                        CRATES_DOCK_DEFAULT_HEIGHT,
                        canvas_area,
                        Some((inspector, CRATES_INSPECTOR_DEFAULT_HEIGHT)),
                    ))
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        let dock_scroll = ScrollHandle::new();
        let inspector_scroll = ScrollHandle::new();
        let dock_check = dock_scroll.clone();
        let insp_check = inspector_scroll.clone();

        let (_view, vcx) = cx.add_window_view(|_window, _cx| CratesResizableHarness {
            dock_scroll,
            inspector_scroll,
        });
        vcx.refresh().expect("refresh crates resizable harness");

        let dock_bounds = dock_check.bounds();
        let insp_bounds = insp_check.bounds();
        assert!(
            dock_bounds.size.height >= px(CRATES_DOCK_MIN_HEIGHT)
                && dock_bounds.size.height <= px(CRATES_DOCK_DEFAULT_HEIGHT + 1.0)
                && dock_bounds.size.width <= px(360.0),
            "crates dock must open compact (~84px) and stay bounded: {dock_bounds:?}"
        );
        assert!(
            dock_check.max_offset().y > px(0.0),
            "crates dock must scroll when chip list exceeds persistent split pane height"
        );
        assert!(
            insp_bounds.size.height >= px(CRATES_INSPECTOR_MIN_HEIGHT)
                && insp_bounds.size.width <= px(360.0),
            "crate inspector drawer must preserve min height and stay bounded: {insp_bounds:?}"
        );
        assert!(
            insp_check.max_offset().y > px(0.0),
            "crate inspector drawer must scroll cleanly inside persistent split panel"
        );
    }

    #[test]
    fn visualizer_persistent_split_clamping_and_drag_direction() {
        assert_eq!(
            clamp_visualizer_split_height(VisualizerSplitSlot::CratesDock, 12.0),
            CRATES_DOCK_MIN_HEIGHT
        );
        assert_eq!(
            clamp_visualizer_split_height(VisualizerSplitSlot::CratesDock, 999.0),
            CRATES_DOCK_MAX_HEIGHT
        );
        assert_eq!(
            clamp_visualizer_split_height(VisualizerSplitSlot::CratesDock, f32::NAN),
            CRATES_DOCK_DEFAULT_HEIGHT
        );
        assert_eq!(
            clamp_visualizer_split_height(VisualizerSplitSlot::CratesInspector, 40.0),
            CRATES_INSPECTOR_MIN_HEIGHT
        );
        assert_eq!(
            clamp_visualizer_split_height(VisualizerSplitSlot::NucleusDock, 900.0),
            NUCLEUS_DOCK_MAX_HEIGHT
        );
        assert_eq!(
            clamp_visualizer_split_height(VisualizerSplitSlot::NucleusPreview, 10.0),
            NUCLEUS_PREVIEW_MIN_HEIGHT
        );

        // Top dock grows downward (+delta_y); bottom panes grow upward (-delta_y).
        assert_eq!(
            compute_visualizer_split_drag_height(VisualizerSplitSlot::CratesDock, 84.0, 20.0),
            104.0
        );
        assert_eq!(
            compute_visualizer_split_drag_height(VisualizerSplitSlot::CratesInspector, 180.0, -30.0),
            210.0
        );
        assert_eq!(
            compute_visualizer_split_drag_height(VisualizerSplitSlot::NucleusDock, 130.0, 40.0),
            90.0
        );
        assert_eq!(
            compute_visualizer_split_drag_height(VisualizerSplitSlot::FeaturesDock, 84.0, 40.0),
            124.0
        );
        assert_eq!(
            compute_visualizer_split_drag_height(VisualizerSplitSlot::FeaturesInspector, 190.0, -30.0),
            220.0
        );
    }

    #[test]
    fn pump_visualizer_gates_by_mode_and_freezes_anim_secs_when_paused() {
        assert!(should_pump_visualizer(
            WorkspaceMode::Chamber,
            false,
            RightRailTab::Visualizer,
            VisualizerMode::Swarm3D,
        ));
        assert!(!should_pump_visualizer(
            WorkspaceMode::Selector,
            false,
            RightRailTab::Visualizer,
            VisualizerMode::Swarm3D,
        ));
        assert!(!should_pump_visualizer(
            WorkspaceMode::Chamber,
            true,
            RightRailTab::Visualizer,
            VisualizerMode::Swarm3D,
        ));
        assert!(!should_pump_visualizer(
            WorkspaceMode::Chamber,
            false,
            RightRailTab::Git,
            VisualizerMode::Swarm3D,
        ));
        assert!(!should_pump_visualizer(
            WorkspaceMode::Chamber,
            false,
            RightRailTab::Visualizer,
            VisualizerMode::CratesAndModules,
        ));
        assert!(!should_pump_visualizer(
            WorkspaceMode::Chamber,
            false,
            RightRailTab::Visualizer,
            VisualizerMode::Features,
        ));
        assert!(!should_pump_visualizer(
            WorkspaceMode::Chamber,
            false,
            RightRailTab::Visualizer,
            VisualizerMode::NucleusGraph,
        ));

        // Paused & idle (e.g. after Iso/Top/Focus Orch): neither yaw nor anim_secs moves.
        let mut yaw = 0.785;
        let mut anim_secs = 12.5;
        let notified = step_visualizer_animation(&mut yaw, &mut anim_secs, false, false, 0.1);
        assert!(!notified);
        assert_eq!(yaw, 0.785);
        assert_eq!(anim_secs, 12.5);

        // Paused with excited nodes: anim_secs advances for halo pulses, yaw stays fixed.
        let notified_excited =
            step_visualizer_animation(&mut yaw, &mut anim_secs, false, true, 0.1);
        assert!(notified_excited);
        assert_eq!(yaw, 0.785);
        assert!((anim_secs - 12.6).abs() < 1e-5);

        // Auto-spin active: both yaw and anim_secs advance.
        let notified_spin = step_visualizer_animation(&mut yaw, &mut anim_secs, true, false, 0.1);
        assert!(notified_spin);
        assert!((yaw - (0.785 + 0.028)).abs() < 1e-5);
        assert!((anim_secs - 12.7).abs() < 1e-5);
    }

    #[test]
    fn swarm_3d_catalogue_filter_and_camera_presets() {
        let roster = vec![
            RosterRow {
                id: "cli-agy".into(),
                display_name: Some("Agy".into()),
                state: hadron_lattice::QuarkState::Ground,
                mode: hadron_lattice::Mode::Bypass,
                mode_is_override: false,
                vendor: "google".into(),
                model: "gemini".into(),
                flavor: Some(hadron_lattice::Flavor::Orchestrator),
                transport: hadron_lattice::Transport::Cli,
                effort: None,
                enabled: true,
                adopted: true,
                tokens: 100,
                unknown_turns: 0,
            },
            RosterRow {
                id: "acp-claude".into(),
                display_name: Some("Claude".into()),
                state: hadron_lattice::QuarkState::Ground,
                mode: hadron_lattice::Mode::Auto,
                mode_is_override: false,
                vendor: "anthropic".into(),
                model: "claude".into(),
                flavor: Some(hadron_lattice::Flavor::Worker),
                transport: hadron_lattice::Transport::Acp,
                effort: None,
                enabled: true,
                adopted: false,
                tokens: 0,
                unknown_turns: 0,
            },
            RosterRow {
                id: "acp-codex".into(),
                display_name: Some("Codex".into()),
                state: hadron_lattice::QuarkState::Ground,
                mode: hadron_lattice::Mode::Auto,
                mode_is_override: false,
                vendor: "openai".into(),
                model: "codex".into(),
                flavor: Some(hadron_lattice::Flavor::Worker),
                transport: hadron_lattice::Transport::Acp,
                effort: None,
                enabled: false,
                adopted: true,
                tokens: 0,
                unknown_turns: 0,
            },
        ];

        let (seated_on, cat_on) = partition_swarm_roster(&roster, true);
        assert_eq!(seated_on.len(), 1);
        assert_eq!(seated_on[0].id, "cli-agy");
        assert_eq!(cat_on.len(), 2);

        let (seated_off, cat_off) = partition_swarm_roster(&roster, false);
        assert_eq!(seated_off.len(), 1);
        assert!(cat_off.is_empty());

        // Camera presets: Iso is non-zero 3/4 orbit; Top aims down from north pole;
        // FocusOrch centers the orchestrator in front hemisphere.
        let (iso_yaw, iso_pitch) = swarm_camera_preset_angles(SwarmCameraPreset::Iso, None);
        assert!(iso_yaw > 0.0 && iso_pitch > 0.0);

        let (top_yaw, top_pitch) = swarm_camera_preset_angles(SwarmCameraPreset::Top, None);
        let top_pole = Point3D::from_spherical(100.0, PI * 0.5, 0.0);
        let rot_top = Rotation3D::new(top_yaw, top_pitch).transform(top_pole);
        assert!(rot_top.z > 90.0, "Top preset must place north pole near viewer: {rot_top:?}");

        let (orch_yaw, orch_pitch) =
            swarm_camera_preset_angles(SwarmCameraPreset::FocusOrch, Some((1.12, 0.0)));
        let orch_p = Point3D::from_spherical(100.0, 1.12, 0.0);
        let rot_orch = Rotation3D::new(orch_yaw, orch_pitch).transform(orch_p);
        assert!(rot_orch.z > 0.0 && rot_orch.x.abs() < 1e-2 && rot_orch.y.abs() < 1e-2);

        // Fallback when no orchestrator is seated matches default apex (1.12, 0.0)
        assert_eq!(
            swarm_camera_preset_angles(SwarmCameraPreset::FocusOrch, None),
            (orch_yaw, orch_pitch)
        );
    }

    #[test]
    fn filter_crate_names_and_copy_path_payload_handle_queries_and_modified_flags() {
        let all = vec![
            "hadron".to_string(),
            "hadron-chamber".to_string(),
            "hadron-forge".to_string(),
            "hadron-gatekeeper".to_string(),
            "hadron-gluon".to_string(),
            "hadron-lattice".to_string(),
        ];
        let direct: HashSet<String> = ["hadron-chamber".to_string()].into_iter().collect();
        let impacted: HashSet<String> = ["hadron".to_string(), "hadron-gluon".to_string()]
            .into_iter()
            .collect();

        // Unfiltered returns full slice in order.
        assert_eq!(
            filter_crate_names(&all, "   ", false, &direct, &impacted),
            all
        );

        // Case-insensitive substring query.
        assert_eq!(
            filter_crate_names(&all, "  GATE ", false, &direct, &impacted),
            vec!["hadron-gatekeeper".to_string()]
        );

        // Modified / Impacted toggle only.
        assert_eq!(
            filter_crate_names(&all, "", true, &direct, &impacted),
            vec![
                "hadron".to_string(),
                "hadron-chamber".to_string(),
                "hadron-gluon".to_string(),
            ]
        );

        // Combined query + Modified / Impacted.
        assert_eq!(
            filter_crate_names(&all, "glu", true, &direct, &impacted),
            vec!["hadron-gluon".to_string()]
        );
        assert!(filter_crate_names(&all, "gate", true, &direct, &impacted).is_empty());

        // Crate inspector path copy payload helper.
        let (path, toast) = crate_copy_path_payload("hadron-chamber", " crates/hadron-chamber ")
            .expect("non-empty relative dir produces copy payload");
        assert_eq!(path, "crates/hadron-chamber");
        assert!(toast.contains("hadron-chamber") && toast.contains("crates/hadron-chamber"));
        assert!(crate_copy_path_payload("hadron-chamber", "   ").is_none());
    }

    #[test]
    fn visualizer_canvases_gate_mouse_up_and_eliminate_global_swarm_drag_atomic() {
        let vis_src = include_str!("visualizer.rs");
        let vis_prod = vis_src.split("#[cfg(test)]\nmod tests").next().unwrap_or(vis_src);
        assert!(
            !vis_prod.contains("SWARM_3D_DRAG_MOVED"),
            "Swarm 3D drag state must live on Chamber (visualizer_drag_moved), not a process-global AtomicBool"
        );
        let legend_idx = vis_prod
            .find("fn swarm_3d_legend_pill()")
            .expect("swarm_3d_legend_pill must exist");
        let legend_window = &vis_prod[legend_idx..vis_prod.len().min(legend_idx + 900)];
        assert!(
            legend_window.contains(".on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())")
                && legend_window.contains(".on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())"),
            "swarm_3d_legend_pill must stop MouseDown+MouseUp bubbling"
        );

        let swarm_idx = vis_prod
            .find(".id(\"swarm-3d-canvas-viewport\")")
            .expect("#swarm-3d-canvas-viewport must exist");
        let swarm_window = &vis_prod[swarm_idx..vis_prod.len().min(swarm_idx + 1400)];
        assert!(
            swarm_window.contains("let had_canvas_mouse_down = this.visualizer_last_mouse.take().is_some();")
                && swarm_window.contains("if had_canvas_mouse_down && !moved"),
            "#swarm-3d-canvas-viewport must gate on_mouse_up selection/deselection on had_canvas_mouse_down"
        );

        // Cross-canvas invariant check: every interactive Visualizer canvas that handles
        // selection/deselection on MouseUpEvent must gate on `had_canvas_mouse_down`.
        for (name, src) in [
            ("visualizer.rs", include_str!("visualizer.rs")),
            ("features_graph.rs", include_str!("features_graph.rs")),
            ("nucleus_graph.rs", include_str!("nucleus_graph.rs")),
        ] {
            let prod = src.split("#[cfg(test)]\nmod tests").next().unwrap_or(src);
            assert!(
                prod.contains("had_canvas_mouse_down"),
                "{name} must gate canvas on_mouse_up selection/deselection on had_canvas_mouse_down"
            );
        }
    }
}
