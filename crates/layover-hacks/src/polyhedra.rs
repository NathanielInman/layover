//! The uniform polyhedra Facet Bloom shows, built once as Tier M meshes.
//!
//! The convex ones come from Wythoff's kaleidoscope: three mirrors bound a
//! spherical triangle of the tetrahedral, octahedral or icosahedral group, a
//! generator point sits in it at equal distance from the mirrors it is off,
//! and its images under the group are the vertices. Snubs use the rotations
//! only, with the generator solved so every edge is the same length. The four
//! Kepler-Poinsot stars join the vertices of an icosahedron or dodecahedron
//! into pentagons, pentagrams or triangles across the solid.
//!
//! Every face belongs to a class by the symmetry axis it is centered on: the
//! triangle's corner A (the 3, 4 or 5-fold axis), corner B (the 3-fold
//! axis), corner C (the 2-fold axis), or none for a snub's twisted
//! triangles. Each class of each solid is its own mesh draw, so the shader
//! colors faces by class and the colors carry through as one solid grows
//! out of the last.

use crate::mesh::{MeshData, MeshVertex};
use crate::{MeshDraw, MeshSource};
use std::sync::OnceLock;

type V3 = [f64; 3];

#[derive(Clone, Copy, Debug)]
enum Group {
    Tetra,
    Octa,
    Icosa,
}

#[derive(Clone, Copy, Debug)]
enum Build {
    /// The generator sits off the mirrors opposite corners A, B and C
    /// marked true.
    Wythoff(Group, [bool; 3]),
    /// The rotations only, edges equal.
    Snub(Group),
    /// The vertices of an icosahedral Wythoff solid, joined into faces across
    /// the nearest plane above the center on each axis of a class, stepping
    /// `step` around the ring (2 makes a pentagram).
    Star { verts: [bool; 3], class: u8, step: usize },
}

/// The solids in the order the hack shows them: each family's truncation
/// walk, so neighbors grow out of one another.
const SOLIDS: [(&str, Build); 22] = [
    ("tetrahedron", Build::Wythoff(Group::Tetra, [false, true, false])),
    ("truncated tetrahedron", Build::Wythoff(Group::Tetra, [false, true, true])),
    ("cube", Build::Wythoff(Group::Octa, [false, true, false])),
    ("truncated cube", Build::Wythoff(Group::Octa, [false, true, true])),
    ("cuboctahedron", Build::Wythoff(Group::Octa, [false, false, true])),
    ("truncated octahedron", Build::Wythoff(Group::Octa, [true, false, true])),
    ("octahedron", Build::Wythoff(Group::Octa, [true, false, false])),
    ("rhombicuboctahedron", Build::Wythoff(Group::Octa, [true, true, false])),
    ("truncated cuboctahedron", Build::Wythoff(Group::Octa, [true, true, true])),
    ("snub cube", Build::Snub(Group::Octa)),
    ("dodecahedron", Build::Wythoff(Group::Icosa, [false, true, false])),
    ("truncated dodecahedron", Build::Wythoff(Group::Icosa, [false, true, true])),
    ("icosidodecahedron", Build::Wythoff(Group::Icosa, [false, false, true])),
    ("truncated icosahedron", Build::Wythoff(Group::Icosa, [true, false, true])),
    ("icosahedron", Build::Wythoff(Group::Icosa, [true, false, false])),
    ("rhombicosidodecahedron", Build::Wythoff(Group::Icosa, [true, true, false])),
    ("truncated icosidodecahedron", Build::Wythoff(Group::Icosa, [true, true, true])),
    ("snub dodecahedron", Build::Snub(Group::Icosa)),
    (
        "small stellated dodecahedron",
        Build::Star { verts: [true, false, false], class: 0, step: 2 },
    ),
    ("great dodecahedron", Build::Star { verts: [true, false, false], class: 0, step: 1 }),
    (
        "great stellated dodecahedron",
        Build::Star { verts: [false, true, false], class: 0, step: 2 },
    ),
    ("great icosahedron", Build::Star { verts: [true, false, false], class: 1, step: 1 }),
];

/// Each mesh draw as `solid * 4 + class`. `facet-bloom.wgsl` keeps the same
/// table; a test holds them together.
pub const DRAWS: [u32; 41] = [
    0, 4, 5, 8, 12, 13, 16, 17, 20, 21, 25, 28, 29, 30, 32, 33, 34, 36, 37, 39, 40, 44, 45, 48, 49,
    52, 53, 57, 60, 61, 62, 64, 65, 66, 68, 69, 71, 72, 76, 80, 85,
];

/// One draw per face class per solid, one instance each.
pub const MESH_DRAWS: &[MeshDraw] = &[
    draw::<0>(),
    draw::<1>(),
    draw::<2>(),
    draw::<3>(),
    draw::<4>(),
    draw::<5>(),
    draw::<6>(),
    draw::<7>(),
    draw::<8>(),
    draw::<9>(),
    draw::<10>(),
    draw::<11>(),
    draw::<12>(),
    draw::<13>(),
    draw::<14>(),
    draw::<15>(),
    draw::<16>(),
    draw::<17>(),
    draw::<18>(),
    draw::<19>(),
    draw::<20>(),
    draw::<21>(),
    draw::<22>(),
    draw::<23>(),
    draw::<24>(),
    draw::<25>(),
    draw::<26>(),
    draw::<27>(),
    draw::<28>(),
    draw::<29>(),
    draw::<30>(),
    draw::<31>(),
    draw::<32>(),
    draw::<33>(),
    draw::<34>(),
    draw::<35>(),
    draw::<36>(),
    draw::<37>(),
    draw::<38>(),
    draw::<39>(),
    draw::<40>(),
];

const fn draw<const I: usize>() -> MeshDraw {
    MeshDraw { mesh: MeshSource::Custom(part::<I>), instances: 1 }
}

fn part<const I: usize>() -> MeshData {
    let entry = DRAWS[I];
    mesh(&solids()[(entry / 4) as usize].faces, (entry % 4) as u8)
}

/// One flat face: its class, outward normal, center and corners in drawing
/// order (counterclockwise seen from outside).
#[derive(Clone, Debug)]
struct Face {
    class: u8,
    normal: V3,
    center: V3,
    ring: Vec<V3>,
}

#[derive(Clone, Debug)]
struct Solid {
    faces: Vec<Face>,
}

fn solids() -> &'static [Solid] {
    static SOLIDS_BUILT: OnceLock<Vec<Solid>> = OnceLock::new();
    SOLIDS_BUILT.get_or_init(|| SOLIDS.iter().map(|(_, b)| build(*b)).collect())
}

/// How far the nearest drawn point of each solid sits from its center, with
/// every solid scaled to a circumradius of 1. A solid scaled under another's
/// inner radius is hidden inside it.
pub fn inner_radii() -> Vec<f32> {
    solids()
        .iter()
        .map(|s| {
            let mut best = f64::MAX;
            for f in &s.faces {
                for (i, a) in f.ring.iter().enumerate() {
                    let b = f.ring[(i + 1) % f.ring.len()];
                    best = best.min(origin_to_triangle(f.center, *a, b));
                }
            }
            best as f32
        })
        .collect()
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn mul(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: V3) -> V3 {
    mul(a, 1.0 / len(a))
}

fn reflect(v: V3, m: V3) -> V3 {
    sub(v, mul(m, 2.0 * dot(v, m)))
}

/// The corners A, B and C of the group's fundamental triangle and the
/// mirrors opposite them, each facing its corner.
fn kaleidoscope(group: Group) -> ([V3; 3], [V3; 3]) {
    let phi = 0.5 * (1.0 + 5f64.sqrt());
    let corners = match group {
        Group::Tetra => [[1.0, 1.0, 1.0], [1.0, -1.0, 1.0], [1.0, 0.0, 0.0]],
        Group::Octa => [[0.0, 0.0, 1.0], [1.0, 1.0, 1.0], [1.0, 0.0, 1.0]],
        Group::Icosa => [[0.0, 1.0, phi], [phi, 0.0, 2.0 * phi + 1.0], [0.0, 0.0, 1.0]],
    }
    .map(unit);
    let [a, b, c] = corners;
    let mirrors = [(b, c, a), (c, a, b), (a, b, c)].map(|(p, q, facing)| {
        let m = unit(cross(p, q));
        if dot(m, facing) < 0.0 { mul(m, -1.0) } else { m }
    });
    (corners, mirrors)
}

/// The point on the sphere at equal distance from the mirrors marked true
/// and on the others.
fn generator(mirrors: &[V3; 3], off: [bool; 3]) -> V3 {
    let [m0, m1, m2] = *mirrors;
    let rhs = off.map(|o| if o { 1.0 } else { 0.0 });
    let det = dot(m0, cross(m1, m2));
    // Cramer's rule on the rows m0, m1, m2.
    let x = add(
        add(mul(cross(m1, m2), rhs[0]), mul(cross(m2, m0), rhs[1])),
        mul(cross(m0, m1), rhs[2]),
    );
    unit(mul(x, 1.0 / det))
}

/// Every image of `seed` under the maps, closed.
fn orbit(seed: V3, maps: &[&dyn Fn(V3) -> V3]) -> Vec<V3> {
    let mut out = vec![seed];
    let mut i = 0;
    while i < out.len() {
        for f in maps {
            let p = f(out[i]);
            if !out.iter().any(|q| len(sub(*q, p)) < 1e-7) {
                out.push(p);
            }
        }
        i += 1;
    }
    out
}

fn reflection_orbit(seed: V3, mirrors: &[V3; 3]) -> Vec<V3> {
    let [m0, m1, m2] = *mirrors;
    orbit(seed, &[&|v| reflect(v, m0), &|v| reflect(v, m1), &|v| reflect(v, m2)])
}

/// The snub generator: the point the three corner rotations move by the
/// same distance.
fn snub_generator(mirrors: &[V3; 3]) -> V3 {
    let [ma, mb, mc] = *mirrors;
    let ra = |v: V3| reflect(reflect(v, mc), mb);
    let rb = |v: V3| reflect(reflect(v, ma), mc);
    let rc = |v: V3| reflect(reflect(v, mb), ma);
    let f = |v: V3| {
        let dc = len(sub(v, rc(v)));
        [len(sub(v, ra(v))) - dc, len(sub(v, rb(v))) - dc]
    };
    let mut x = generator(mirrors, [true; 3]);
    for _ in 0..64 {
        let helper = if x[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let e1 = unit(cross(x, helper));
        let e2 = cross(x, e1);
        let f0 = f(x);
        if f0[0].abs() + f0[1].abs() < 1e-14 {
            break;
        }
        let h = 1e-7;
        let fu = f(unit(add(x, mul(e1, h))));
        let fv = f(unit(add(x, mul(e2, h))));
        let j = [
            [(fu[0] - f0[0]) / h, (fv[0] - f0[0]) / h],
            [(fu[1] - f0[1]) / h, (fv[1] - f0[1]) / h],
        ];
        let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
        let du = (-f0[0] * j[1][1] + f0[1] * j[0][1]) / det;
        let dv = (-f0[1] * j[0][0] + f0[0] * j[1][0]) / det;
        x = unit(add(x, add(mul(e1, du), mul(e2, dv))));
    }
    x
}

fn wythoff_vertices(group: Group, off: [bool; 3]) -> Vec<V3> {
    let (_, mirrors) = kaleidoscope(group);
    reflection_orbit(generator(&mirrors, off), &mirrors)
}

fn build(b: Build) -> Solid {
    match b {
        Build::Wythoff(group, off) => convex(group, wythoff_vertices(group, off)),
        Build::Snub(group) => {
            let (_, mirrors) = kaleidoscope(group);
            let [ma, mb, mc] = mirrors;
            let ra = move |v: V3| reflect(reflect(v, mc), mb);
            let rb = move |v: V3| reflect(reflect(v, ma), mc);
            convex(group, orbit(snub_generator(&mirrors), &[&ra, &rb]))
        }
        Build::Star { verts, class, step } => star(verts, class, step),
    }
}

/// Each class's axes: the orbits of the triangle's corners.
fn class_axes(group: Group) -> [Vec<V3>; 3] {
    let (corners, mirrors) = kaleidoscope(group);
    corners.map(|c| reflection_orbit(c, &mirrors))
}

fn classify(normal: V3, axes: &[Vec<V3>; 3]) -> u8 {
    for (k, set) in axes.iter().enumerate() {
        if set.iter().any(|a| dot(*a, normal) > 1.0 - 1e-9) {
            return k as u8;
        }
    }
    3
}

/// The faces of a convex solid whose edges are all the shortest distance
/// between its vertices: every plane through a vertex and two of its
/// neighbors that leaves the whole solid on one side.
fn convex(group: Group, vertices: Vec<V3>) -> Solid {
    let n = vertices.len();
    let mut edge = f64::MAX;
    for i in 0..n {
        for j in i + 1..n {
            edge = edge.min(len(sub(vertices[i], vertices[j])));
        }
    }
    let neighbors: Vec<Vec<usize>> = (0..n)
        .map(|i| {
            (0..n)
                .filter(|&j| j != i && len(sub(vertices[i], vertices[j])) < edge * (1.0 + 1e-6))
                .collect()
        })
        .collect();
    let axes = class_axes(group);
    let mut seen: Vec<Vec<usize>> = Vec::new();
    let mut faces = Vec::new();
    for (a, nbrs) in neighbors.iter().enumerate() {
        for (k, &b) in nbrs.iter().enumerate() {
            for &c in &nbrs[k + 1..] {
                let va = vertices[a];
                let mut normal = cross(sub(vertices[b], va), sub(vertices[c], va));
                if len(normal) < 1e-9 {
                    continue;
                }
                normal = unit(normal);
                if dot(normal, va) < 0.0 {
                    normal = mul(normal, -1.0);
                }
                let d = dot(normal, va);
                if vertices.iter().any(|v| dot(normal, *v) > d + 1e-9) {
                    continue;
                }
                let mut members: Vec<usize> =
                    (0..n).filter(|&i| (dot(normal, vertices[i]) - d).abs() < 1e-9).collect();
                members.sort_unstable();
                if seen.contains(&members) {
                    continue;
                }
                seen.push(members.clone());
                let pts: Vec<V3> = members.iter().map(|&i| vertices[i]).collect();
                faces.push(polygon(classify(normal, &axes), normal, &pts, 1));
            }
        }
    }
    Solid { faces }
}

/// A face across the points `pts`, all in the plane facing `normal`, joined
/// every `step`th point around their center.
fn polygon(class: u8, normal: V3, pts: &[V3], step: usize) -> Face {
    let mut center = [0.0; 3];
    for p in pts {
        center = add(center, *p);
    }
    center = mul(center, 1.0 / pts.len() as f64);
    let e1 = unit(sub(pts[0], center));
    let e2 = cross(normal, e1);
    let mut sorted: Vec<(f64, V3)> = pts
        .iter()
        .map(|p| {
            let d = sub(*p, center);
            (dot(d, e2).atan2(dot(d, e1)), *p)
        })
        .collect();
    sorted.sort_by(|x, y| x.0.total_cmp(&y.0));
    let ring = (0..pts.len()).map(|i| sorted[(i * step) % pts.len()].1).collect();
    Face { class, normal, center, ring }
}

/// A Kepler-Poinsot star: on each axis of `class`, the ring of vertices in
/// the nearest plane above the center, joined every `step`th vertex.
fn star(verts: [bool; 3], class: u8, step: usize) -> Solid {
    let vertices = wythoff_vertices(Group::Icosa, verts);
    let axes = class_axes(Group::Icosa);
    let mut faces = Vec::new();
    for axis in &axes[class as usize] {
        let height =
            vertices.iter().map(|v| dot(*v, *axis)).filter(|h| *h > 1e-6).fold(f64::MAX, f64::min);
        let ring: Vec<V3> =
            vertices.iter().filter(|v| (dot(**v, *axis) - height).abs() < 1e-6).copied().collect();
        faces.push(polygon(class, *axis, &ring, step));
    }
    Solid { faces }
}

/// The faces of `class` as flat fans from their centers.
fn mesh(faces: &[Face], class: u8) -> MeshData {
    let mut m = MeshData::default();
    let f32s = |v: V3| [v[0] as f32, v[1] as f32, v[2] as f32];
    for f in faces.iter().filter(|f| f.class == class) {
        let normal = f32s(f.normal);
        let base = m.vertices.len() as u32;
        m.vertices.push(MeshVertex { pos: f32s(f.center), normal, uv: [0.5, 0.5] });
        let n = f.ring.len();
        for (i, p) in f.ring.iter().enumerate() {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            m.vertices.push(MeshVertex {
                pos: f32s(*p),
                normal,
                uv: [0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin()],
            });
        }
        for i in 0..n as u32 {
            m.indices.extend_from_slice(&[base, base + 1 + i, base + 1 + (i + 1) % n as u32]);
        }
    }
    m
}

/// The distance from the origin to the triangle `a b c`.
fn origin_to_triangle(a: V3, b: V3, c: V3) -> f64 {
    // Ericson, Real-Time Collision Detection, 5.1.5, for the point (0, 0, 0).
    let p = [0.0; 3];
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return len(a);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return len(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return len(add(a, mul(ab, d1 / (d1 - d3))));
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return len(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return len(add(a, mul(ac, d2 / (d2 - d6))));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return len(add(b, mul(sub(c, b), w)));
    }
    let denom = 1.0 / (va + vb + vc);
    len(add(a, add(mul(ab, vb * denom), mul(ac, vc * denom))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every corner of the solid's faces, once.
    fn corners(s: &Solid) -> Vec<V3> {
        let mut out: Vec<V3> = Vec::new();
        for p in s.faces.iter().flat_map(|f| &f.ring) {
            if !out.iter().any(|q| len(sub(*q, *p)) < 1e-7) {
                out.push(*p);
            }
        }
        out
    }

    /// Vertex count and faces by corner count for each solid, in order.
    const EXPECTED: [(usize, &[(usize, usize)]); 22] = [
        (4, &[(3, 4)]),
        (12, &[(3, 4), (6, 4)]),
        (8, &[(4, 6)]),
        (24, &[(3, 8), (8, 6)]),
        (12, &[(3, 8), (4, 6)]),
        (24, &[(4, 6), (6, 8)]),
        (6, &[(3, 8)]),
        (24, &[(3, 8), (4, 18)]),
        (48, &[(4, 12), (6, 8), (8, 6)]),
        (24, &[(3, 32), (4, 6)]),
        (20, &[(5, 12)]),
        (60, &[(3, 20), (10, 12)]),
        (30, &[(3, 20), (5, 12)]),
        (60, &[(5, 12), (6, 20)]),
        (12, &[(3, 20)]),
        (60, &[(3, 20), (4, 30), (5, 12)]),
        (120, &[(4, 30), (6, 20), (10, 12)]),
        (60, &[(3, 80), (5, 12)]),
        (12, &[(5, 12)]),
        (12, &[(5, 12)]),
        (20, &[(5, 12)]),
        (12, &[(3, 20)]),
    ];

    #[test]
    fn every_solid_has_its_vertices_and_faces() {
        for (i, (s, (verts, faces))) in solids().iter().zip(EXPECTED).enumerate() {
            let name = SOLIDS[i].0;
            assert_eq!(corners(s).len(), verts, "{name} vertices");
            let mut counts = std::collections::BTreeMap::new();
            for f in &s.faces {
                *counts.entry(f.ring.len()).or_insert(0usize) += 1;
            }
            let want: std::collections::BTreeMap<usize, usize> = faces.iter().copied().collect();
            assert_eq!(counts, want, "{name} faces by corners");
            for v in &corners(s) {
                assert!((len(*v) - 1.0).abs() < 1e-9, "{name} vertex off the unit sphere");
            }
        }
    }

    #[test]
    fn convex_solids_have_equal_edges_and_regular_faces() {
        for (s, (name, _)) in solids().iter().zip(SOLIDS).take(18) {
            let mut edges = Vec::new();
            for f in &s.faces {
                for (i, a) in f.ring.iter().enumerate() {
                    edges.push(len(sub(*a, f.ring[(i + 1) % f.ring.len()])));
                }
            }
            let lo = edges.iter().cloned().fold(f64::MAX, f64::min);
            let hi = edges.iter().cloned().fold(0.0, f64::max);
            assert!(hi - lo < 1e-7, "{name} edges run {lo} to {hi}");
            let euler = corners(s).len() + s.faces.len() - edges.len() / 2;
            assert_eq!(euler, 2, "{name} Euler characteristic");
        }
    }

    #[test]
    fn faces_wind_counterclockwise_around_their_normals() {
        for (s, (name, _)) in solids().iter().zip(SOLIDS) {
            for f in &s.faces {
                for (i, a) in f.ring.iter().enumerate() {
                    let b = f.ring[(i + 1) % f.ring.len()];
                    let n = cross(sub(*a, f.center), sub(b, f.center));
                    assert!(dot(n, f.normal) > 1e-6, "{name} face winds the wrong way");
                }
            }
        }
    }

    #[test]
    fn the_draws_cover_every_class_of_every_solid_once() {
        let mut want = Vec::new();
        for (i, s) in solids().iter().enumerate() {
            let mut classes: Vec<u32> = s.faces.iter().map(|f| f.class as u32).collect();
            classes.sort_unstable();
            classes.dedup();
            want.extend(classes.into_iter().map(|c| i as u32 * 4 + c));
        }
        assert_eq!(DRAWS.to_vec(), want);
        assert_eq!(MESH_DRAWS.len(), DRAWS.len());
        for d in MESH_DRAWS {
            d.mesh.build().validate().unwrap();
        }
    }

    /// The shader's copies of the draw table and the inner radii.
    #[test]
    fn the_shader_tables_match() {
        let src = include_str!("hacks/facet-bloom.wgsl");
        let table = |name: &str| -> Vec<f64> {
            let start = src.find(name).unwrap_or_else(|| panic!("no {name} in the shader"));
            let body = &src[start..];
            let open = body.find('(').unwrap();
            let close = body.find(')').unwrap();
            body[open + 1..close]
                .split(',')
                .map(|x| x.trim().trim_end_matches('u'))
                .filter(|x| !x.is_empty())
                .map(|x| x.parse().unwrap())
                .collect()
        };
        let draws: Vec<u32> = table("DRAW_TABLE").iter().map(|x| *x as u32).collect();
        assert_eq!(draws, DRAWS.to_vec(), "DRAW_TABLE in facet-bloom.wgsl");
        let inner = table("INNER_TABLE");
        let want = inner_radii();
        assert_eq!(inner.len(), want.len());
        for (i, (got, want)) in inner.iter().zip(&want).enumerate() {
            assert!(
                (*got as f32 - want).abs() < 0.002,
                "INNER_TABLE[{i}] ({}) is {got}, built {want:.4}",
                SOLIDS[i].0
            );
        }
    }
}
