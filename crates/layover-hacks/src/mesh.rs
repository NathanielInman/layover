//! Procedural 3D mesh data and built-in primitives for Tier M hacks (`mesh: Some(...)`).

use anyhow::{Result, bail};
use bytemuck::{Pod, Zeroable};
use std::f32::consts::TAU;

/// Interleaved vertex shared by every Tier M mesh primitive.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

impl MeshVertex {
    pub const ATTRIBS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
    ];

    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: size_of::<MeshVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &Self::ATTRIBS,
    };
}

/// Indexed triangle mesh in unit object space (`TriangleList`, CCW outward).
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    /// Verify vertices and triangle indices are valid and finite before GPU upload.
    pub fn validate(&self) -> Result<()> {
        if self.vertices.is_empty() {
            bail!("mesh has no vertices");
        }
        if self.indices.is_empty() {
            bail!("mesh has no indices");
        }
        if !self.indices.len().is_multiple_of(3) {
            bail!("mesh index count {} is not a multiple of 3", self.indices.len());
        }
        for (i, v) in self.vertices.iter().enumerate() {
            if !v.pos.into_iter().chain(v.normal).chain(v.uv).all(f32::is_finite) {
                bail!("mesh vertex {i} has non-finite data");
            }
        }
        let n = self.vertices.len();
        for (i, &idx) in self.indices.iter().enumerate() {
            if idx as usize >= n {
                bail!("mesh index {idx} at {i} exceeds vertex count {n}");
            }
        }
        Ok(())
    }
}

/// Geometry source for one Tier M `MeshDraw`.
#[derive(Clone, Copy, Debug)]
pub enum MeshSource {
    Cube,
    Sphere,
    Cylinder,
    Torus,
    Cone,
    Octahedron,
    Icosahedron,
    HexPrism,
    Gear,
    /// An involute spur gear or ring gear in module units (see [`GearSpec`]).
    Involute(GearSpec),
    Custom(fn() -> MeshData),
}

/// An involute spur gear (20 degree pressure angle) in module units: the
/// pitch radius is `teeth / 2`, so two gears built here mesh when their
/// centers sit `(teeth_a + teeth_b) / 2` apart, scaled alike. The gear lies in
/// the XY plane facing +Z with tooth 0 centered on +X. An internal (ring)
/// gear carries its teeth inside a plain rim, tooth 0 also on +X; a pinion
/// of `p` teeth rolls inside it at `(teeth - p) / 2` from its center.
#[derive(Clone, Copy, Debug)]
pub struct GearSpec {
    /// Tooth count, at least 8.
    pub teeth: u32,
    /// Face width along Z, in modules.
    pub width: f32,
    /// Spokes between a raised hub and the rim; 0 for a solid web.
    pub spokes: u32,
    /// Teeth on the inside of a ring, for planetary sets.
    pub internal: bool,
}

impl GearSpec {
    /// Radius of the bore (and so of an axle through it), in modules.
    pub fn bore(self) -> f32 {
        (self.teeth as f32 * 0.09).max(0.7)
    }
}

impl MeshSource {
    /// Build unit-scale triangle geometry centered at the origin.
    pub fn build(self) -> MeshData {
        match self {
            MeshSource::Cube => cube(),
            MeshSource::Sphere => sphere(24, 16),
            MeshSource::Cylinder => cylinder(24),
            MeshSource::Torus => torus(0.35, 0.15, 28, 14),
            MeshSource::Cone => cone(24),
            MeshSource::Octahedron => octahedron(),
            MeshSource::Icosahedron => icosahedron(),
            MeshSource::HexPrism => hex_prism(),
            MeshSource::Gear => gear(12),
            MeshSource::Involute(spec) => involute_gear(spec),
            MeshSource::Custom(f) => f(),
        }
    }
}

fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-8);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn push_quad(m: &mut MeshData, a: u32, b: u32, c: u32, d: u32) {
    m.indices.extend_from_slice(&[a, b, c, a, c, d]);
}

fn push_outward_flat_tri(m: &mut MeshData, p0: [f32; 3], mut p1: [f32; 3], mut p2: [f32; 3]) {
    let mut n = cross3(sub3(p1, p0), sub3(p2, p0));
    let centroid = [p0[0] + p1[0] + p2[0], p0[1] + p1[1] + p2[1], p0[2] + p1[2] + p2[2]];
    if dot3(n, centroid) < 0.0 {
        std::mem::swap(&mut p1, &mut p2);
        n = [-n[0], -n[1], -n[2]];
    }
    let normal = norm3(n);
    let base = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: p0, normal, uv: [0.0, 0.0] });
    m.vertices.push(MeshVertex { pos: p1, normal, uv: [1.0, 0.0] });
    m.vertices.push(MeshVertex { pos: p2, normal, uv: [0.5, 1.0] });
    m.indices.extend_from_slice(&[base, base + 1, base + 2]);
}

fn cube() -> MeshData {
    let mut m = MeshData::default();
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        ([0.0, 0.0, 1.0], [[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [0.5, 0.5, 0.5], [-0.5, 0.5, 0.5]]),
        (
            [0.0, 0.0, -1.0],
            [[0.5, -0.5, -0.5], [-0.5, -0.5, -0.5], [-0.5, 0.5, -0.5], [0.5, 0.5, -0.5]],
        ),
        ([1.0, 0.0, 0.0], [[0.5, -0.5, 0.5], [0.5, -0.5, -0.5], [0.5, 0.5, -0.5], [0.5, 0.5, 0.5]]),
        (
            [-1.0, 0.0, 0.0],
            [[-0.5, -0.5, -0.5], [-0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [-0.5, 0.5, -0.5]],
        ),
        ([0.0, 1.0, 0.0], [[-0.5, 0.5, 0.5], [0.5, 0.5, 0.5], [0.5, 0.5, -0.5], [-0.5, 0.5, -0.5]]),
        (
            [0.0, -1.0, 0.0],
            [[-0.5, -0.5, -0.5], [0.5, -0.5, -0.5], [0.5, -0.5, 0.5], [-0.5, -0.5, 0.5]],
        ),
    ];
    let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    for (normal, pts) in faces {
        let base = m.vertices.len() as u32;
        for (pos, uv) in pts.into_iter().zip(uvs) {
            m.vertices.push(MeshVertex { pos, normal, uv });
        }
        push_quad(&mut m, base, base + 1, base + 2, base + 3);
    }
    m
}

/// UV sphere of radius 0.5 with `segs` segments around and `rings` bands
/// pole to pole, for a `MeshSource::Custom` that needs a finer silhouette
/// than `MeshSource::Sphere`.
pub fn sphere(segs: u32, rings: u32) -> MeshData {
    let mut m = MeshData::default();
    let r = 0.5f32;
    let north = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: [0.0, r, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.5, 0.0] });
    let south = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: [0.0, -r, 0.0], normal: [0.0, -1.0, 0.0], uv: [0.5, 1.0] });

    let ring_count = rings.max(3);
    let inner_rings = ring_count - 1;
    let ring_base = m.vertices.len() as u32;
    for j in 1..ring_count {
        let v = j as f32 / ring_count as f32;
        let phi = v * std::f32::consts::PI;
        let (sp, cp) = (phi.sin(), phi.cos());
        for i in 0..=segs {
            let u = i as f32 / segs as f32;
            let theta = u * TAU;
            let normal = [sp * theta.cos(), cp, -sp * theta.sin()];
            m.vertices.push(MeshVertex {
                pos: [normal[0] * r, normal[1] * r, normal[2] * r],
                normal,
                uv: [u, v],
            });
        }
    }

    let stride = segs + 1;
    for i in 0..segs {
        let a = ring_base + i;
        let b = ring_base + i + 1;
        m.indices.extend_from_slice(&[north, a, b]);
    }
    for j in 0..inner_rings - 1 {
        let r0 = ring_base + j * stride;
        let r1 = r0 + stride;
        for i in 0..segs {
            push_quad(&mut m, r0 + i, r1 + i, r1 + i + 1, r0 + i + 1);
        }
    }
    let last_ring = ring_base + (inner_rings - 1) * stride;
    for i in 0..segs {
        let a = last_ring + i;
        let b = last_ring + i + 1;
        m.indices.extend_from_slice(&[a, south, b]);
    }
    m
}

fn cylinder(segs: u32) -> MeshData {
    let mut m = MeshData::default();
    let r = 0.5f32;
    let side_base = m.vertices.len() as u32;
    for i in 0..=segs {
        let u = i as f32 / segs as f32;
        let theta = u * TAU;
        let nx = theta.cos();
        let nz = -theta.sin();
        m.vertices.push(MeshVertex {
            pos: [nx * r, 0.5, nz * r],
            normal: [nx, 0.0, nz],
            uv: [u, 0.0],
        });
        m.vertices.push(MeshVertex {
            pos: [nx * r, -0.5, nz * r],
            normal: [nx, 0.0, nz],
            uv: [u, 1.0],
        });
    }
    for i in 0..segs {
        let t0 = side_base + i * 2;
        let b0 = t0 + 1;
        let t1 = t0 + 2;
        let b1 = t0 + 3;
        push_quad(&mut m, t0, b0, b1, t1);
    }

    let top_center = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: [0.0, 0.5, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.5, 0.5] });
    let top_rim = m.vertices.len() as u32;
    for i in 0..=segs {
        let theta = (i as f32 / segs as f32) * TAU;
        let (ct, st) = (theta.cos(), theta.sin());
        m.vertices.push(MeshVertex {
            pos: [ct * r, 0.5, -st * r],
            normal: [0.0, 1.0, 0.0],
            uv: [0.5 + 0.5 * ct, 0.5 - 0.5 * st],
        });
    }
    for i in 0..segs {
        m.indices.extend_from_slice(&[top_center, top_rim + i, top_rim + i + 1]);
    }

    let bot_center = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: [0.0, -0.5, 0.0], normal: [0.0, -1.0, 0.0], uv: [0.5, 0.5] });
    let bot_rim = m.vertices.len() as u32;
    for i in 0..=segs {
        let theta = (i as f32 / segs as f32) * TAU;
        let (ct, st) = (theta.cos(), theta.sin());
        m.vertices.push(MeshVertex {
            pos: [ct * r, -0.5, -st * r],
            normal: [0.0, -1.0, 0.0],
            uv: [0.5 + 0.5 * ct, 0.5 + 0.5 * st],
        });
    }
    for i in 0..segs {
        m.indices.extend_from_slice(&[bot_center, bot_rim + i + 1, bot_rim + i]);
    }
    m
}

fn torus(major_r: f32, minor_r: f32, segs_maj: u32, segs_min: u32) -> MeshData {
    let mut m = MeshData::default();
    let stride = segs_min + 1;
    for i in 0..=segs_maj {
        let u = i as f32 / segs_maj as f32;
        let ang_u = u * TAU;
        let (cu, su) = (ang_u.cos(), ang_u.sin());
        for j in 0..=segs_min {
            let v = j as f32 / segs_min as f32;
            let ang_v = v * TAU;
            let (cv, sv) = (ang_v.cos(), ang_v.sin());
            let normal = [cv * cu, cv * su, sv];
            let pos = [(major_r + minor_r * cv) * cu, (major_r + minor_r * cv) * su, minor_r * sv];
            m.vertices.push(MeshVertex { pos, normal, uv: [u, v] });
        }
    }
    for i in 0..segs_maj {
        for j in 0..segs_min {
            let a = i * stride + j;
            let b = (i + 1) * stride + j;
            let c = (i + 1) * stride + j + 1;
            let d = i * stride + j + 1;
            push_quad(&mut m, a, b, c, d);
        }
    }
    m
}

fn cone(segs: u32) -> MeshData {
    let mut m = MeshData::default();
    let r = 0.5f32;
    for i in 0..segs {
        let u0 = i as f32 / segs as f32;
        let u1 = (i + 1) as f32 / segs as f32;
        let t0 = u0 * TAU;
        let t1 = u1 * TAU;
        let tm = 0.5 * (t0 + t1);
        let n0 = norm3([t0.cos(), 0.5, -t0.sin()]);
        let n1 = norm3([t1.cos(), 0.5, -t1.sin()]);
        let nm = norm3([tm.cos(), 0.5, -tm.sin()]);
        let base = m.vertices.len() as u32;
        m.vertices.push(MeshVertex {
            pos: [0.0, 0.5, 0.0],
            normal: nm,
            uv: [0.5 * (u0 + u1), 0.0],
        });
        m.vertices.push(MeshVertex {
            pos: [t0.cos() * r, -0.5, -t0.sin() * r],
            normal: n0,
            uv: [u0, 1.0],
        });
        m.vertices.push(MeshVertex {
            pos: [t1.cos() * r, -0.5, -t1.sin() * r],
            normal: n1,
            uv: [u1, 1.0],
        });
        m.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    let bot_center = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: [0.0, -0.5, 0.0], normal: [0.0, -1.0, 0.0], uv: [0.5, 0.5] });
    let bot_rim = m.vertices.len() as u32;
    for i in 0..=segs {
        let theta = (i as f32 / segs as f32) * TAU;
        let (ct, st) = (theta.cos(), theta.sin());
        m.vertices.push(MeshVertex {
            pos: [ct * r, -0.5, -st * r],
            normal: [0.0, -1.0, 0.0],
            uv: [0.5 + 0.5 * ct, 0.5 + 0.5 * st],
        });
    }
    for i in 0..segs {
        m.indices.extend_from_slice(&[bot_center, bot_rim + i + 1, bot_rim + i]);
    }
    m
}

fn octahedron() -> MeshData {
    let mut m = MeshData::default();
    let v = [
        [0.0, 0.5, 0.0],
        [0.0, -0.5, 0.0],
        [0.5, 0.0, 0.0],
        [-0.5, 0.0, 0.0],
        [0.0, 0.0, 0.5],
        [0.0, 0.0, -0.5],
    ];
    let tris =
        [[0, 4, 2], [0, 2, 5], [0, 5, 3], [0, 3, 4], [1, 2, 4], [1, 5, 2], [1, 3, 5], [1, 4, 3]];
    for [a, b, c] in tris {
        push_outward_flat_tri(&mut m, v[a], v[b], v[c]);
    }
    m
}

fn icosahedron() -> MeshData {
    let mut m = MeshData::default();
    let phi = 0.5 * (1.0 + 5.0f32.sqrt());
    let verts = [
        [-1.0, phi, 0.0],
        [1.0, phi, 0.0],
        [-1.0, -phi, 0.0],
        [1.0, -phi, 0.0],
        [0.0, -1.0, phi],
        [0.0, 1.0, phi],
        [0.0, -1.0, -phi],
        [0.0, 1.0, -phi],
        [phi, 0.0, -1.0],
        [phi, 0.0, 1.0],
        [-phi, 0.0, -1.0],
        [-phi, 0.0, 1.0],
    ]
    .map(|p| {
        let u = norm3(p);
        [u[0] * 0.5, u[1] * 0.5, u[2] * 0.5]
    });
    let tris = [
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    for [a, b, c] in tris {
        push_outward_flat_tri(&mut m, verts[a], verts[b], verts[c]);
    }
    m
}

fn hex_prism() -> MeshData {
    let mut m = MeshData::default();
    let segs = 6u32;
    let r = 0.5f32;
    for i in 0..segs {
        let u0 = i as f32 / segs as f32;
        let u1 = (i + 1) as f32 / segs as f32;
        let t0 = u0 * TAU;
        let t1 = u1 * TAU;
        let tm = 0.5 * (t0 + t1);
        let normal = norm3([tm.cos(), 0.0, -tm.sin()]);
        let base = m.vertices.len() as u32;
        m.vertices.push(MeshVertex {
            pos: [t0.cos() * r, 0.5, -t0.sin() * r],
            normal,
            uv: [u0, 0.0],
        });
        m.vertices.push(MeshVertex {
            pos: [t0.cos() * r, -0.5, -t0.sin() * r],
            normal,
            uv: [u0, 1.0],
        });
        m.vertices.push(MeshVertex {
            pos: [t1.cos() * r, -0.5, -t1.sin() * r],
            normal,
            uv: [u1, 1.0],
        });
        m.vertices.push(MeshVertex {
            pos: [t1.cos() * r, 0.5, -t1.sin() * r],
            normal,
            uv: [u1, 0.0],
        });
        push_quad(&mut m, base, base + 1, base + 2, base + 3);
    }

    let top_center = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: [0.0, 0.5, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.5, 0.5] });
    let top_rim = m.vertices.len() as u32;
    for i in 0..=segs {
        let theta = (i as f32 / segs as f32) * TAU;
        let (ct, st) = (theta.cos(), theta.sin());
        m.vertices.push(MeshVertex {
            pos: [ct * r, 0.5, -st * r],
            normal: [0.0, 1.0, 0.0],
            uv: [0.5 + 0.5 * ct, 0.5 - 0.5 * st],
        });
    }
    for i in 0..segs {
        m.indices.extend_from_slice(&[top_center, top_rim + i, top_rim + i + 1]);
    }

    let bot_center = m.vertices.len() as u32;
    m.vertices.push(MeshVertex { pos: [0.0, -0.5, 0.0], normal: [0.0, -1.0, 0.0], uv: [0.5, 0.5] });
    let bot_rim = m.vertices.len() as u32;
    for i in 0..=segs {
        let theta = (i as f32 / segs as f32) * TAU;
        let (ct, st) = (theta.cos(), theta.sin());
        m.vertices.push(MeshVertex {
            pos: [ct * r, -0.5, -st * r],
            normal: [0.0, -1.0, 0.0],
            uv: [0.5 + 0.5 * ct, 0.5 + 0.5 * st],
        });
    }
    for i in 0..segs {
        m.indices.extend_from_slice(&[bot_center, bot_rim + i + 1, bot_rim + i]);
    }
    m
}

fn gear(teeth: u32) -> MeshData {
    let mut m = MeshData::default();
    let r_tip = 0.50f32;
    let r_root = 0.38f32;
    let r_bore = 0.16f32;
    let hz = 0.12f32;
    let step = TAU / teeth as f32;

    let mut outer_pts = Vec::with_capacity(teeth as usize * 4);
    let mut inner_pts = Vec::with_capacity(teeth as usize * 4);
    for i in 0..teeth {
        let a0 = i as f32 * step;
        let pattern = [
            (a0, r_root),
            (a0 + step * 0.18, r_tip),
            (a0 + step * 0.42, r_tip),
            (a0 + step * 0.60, r_root),
        ];
        for (ang, rad) in pattern {
            let (ca, sa) = (ang.cos(), ang.sin());
            outer_pts.push([rad * ca, rad * sa]);
            inner_pts.push([r_bore * ca, r_bore * sa]);
        }
    }

    let n = outer_pts.len();
    for k in 0..n {
        let k1 = (k + 1) % n;
        let (o0, o1) = (outer_pts[k], outer_pts[k1]);
        let (i0, i1) = (inner_pts[k], inner_pts[k1]);

        let bf = m.vertices.len() as u32;
        for (pos, uv) in [
            ([i0[0], i0[1], hz], [0.5 + i0[0], 0.5 + i0[1]]),
            ([o0[0], o0[1], hz], [0.5 + o0[0], 0.5 + o0[1]]),
            ([o1[0], o1[1], hz], [0.5 + o1[0], 0.5 + o1[1]]),
            ([i1[0], i1[1], hz], [0.5 + i1[0], 0.5 + i1[1]]),
        ] {
            m.vertices.push(MeshVertex { pos, normal: [0.0, 0.0, 1.0], uv });
        }
        push_quad(&mut m, bf, bf + 1, bf + 2, bf + 3);

        let bb = m.vertices.len() as u32;
        for (pos, uv) in [
            ([i0[0], i0[1], -hz], [0.5 + i0[0], 0.5 + i0[1]]),
            ([i1[0], i1[1], -hz], [0.5 + i1[0], 0.5 + i1[1]]),
            ([o1[0], o1[1], -hz], [0.5 + o1[0], 0.5 + o1[1]]),
            ([o0[0], o0[1], -hz], [0.5 + o0[0], 0.5 + o0[1]]),
        ] {
            m.vertices.push(MeshVertex { pos, normal: [0.0, 0.0, -1.0], uv });
        }
        push_quad(&mut m, bb, bb + 1, bb + 2, bb + 3);

        let edge = [o1[0] - o0[0], o1[1] - o0[1]];
        let wall_n = norm3([edge[1], -edge[0], 0.0]);
        let u0 = k as f32 / n as f32;
        let u1 = (k + 1) as f32 / n as f32;
        let bw = m.vertices.len() as u32;
        m.vertices.push(MeshVertex { pos: [o0[0], o0[1], hz], normal: wall_n, uv: [u0, 0.0] });
        m.vertices.push(MeshVertex { pos: [o0[0], o0[1], -hz], normal: wall_n, uv: [u0, 1.0] });
        m.vertices.push(MeshVertex { pos: [o1[0], o1[1], -hz], normal: wall_n, uv: [u1, 1.0] });
        m.vertices.push(MeshVertex { pos: [o1[0], o1[1], hz], normal: wall_n, uv: [u1, 0.0] });
        push_quad(&mut m, bw, bw + 1, bw + 2, bw + 3);

        let ni0 = norm3([-i0[0], -i0[1], 0.0]);
        let ni1 = norm3([-i1[0], -i1[1], 0.0]);
        let bi = m.vertices.len() as u32;
        m.vertices.push(MeshVertex { pos: [i0[0], i0[1], hz], normal: ni0, uv: [u0, 0.0] });
        m.vertices.push(MeshVertex { pos: [i1[0], i1[1], hz], normal: ni1, uv: [u1, 0.0] });
        m.vertices.push(MeshVertex { pos: [i1[0], i1[1], -hz], normal: ni1, uv: [u1, 1.0] });
        m.vertices.push(MeshVertex { pos: [i0[0], i0[1], -hz], normal: ni0, uv: [u0, 1.0] });
        push_quad(&mut m, bi, bi + 1, bi + 2, bi + 3);
    }
    m
}

/// Points around one external involute gear, counterclockwise from tooth 0's
/// trailing root, in module units.
fn involute_profile(teeth: u32) -> Vec<[f32; 2]> {
    const FLANK: usize = 4;
    let n = teeth as f32;
    let alpha = 20f32.to_radians();
    let inv = |a: f32| a.tan() - a;
    let rp = n * 0.5;
    let rb = rp * alpha.cos();
    let ra = rp + 1.0;
    let rf = (rp - 1.25).max(0.5);
    let pitch = TAU / n;
    // A little backlash: each tooth is 48% of the pitch at the pitch circle.
    let psi_b = pitch * 0.24 + inv(alpha);
    let psi = |r: f32| if r <= rb { psi_b } else { psi_b - inv((rb / r).acos()) };
    let r0 = rf.max(rb);
    let flank: Vec<f32> = (0..=FLANK).map(|i| r0 + (ra - r0) * (i as f32 / FLANK as f32)).collect();
    let polar = |r: f32, a: f32| [r * a.cos(), r * a.sin()];
    let mut pts = Vec::with_capacity(teeth as usize * (2 * FLANK + 5));
    for k in 0..teeth {
        let c = k as f32 * pitch;
        // The middle of the root gap before this tooth.
        pts.push(polar(rf, c - pitch * 0.5));
        if rf < rb {
            pts.push(polar(rf, c - psi_b));
        }
        for &r in &flank {
            pts.push(polar(r, c - psi(r)));
        }
        for &r in flank.iter().rev() {
            pts.push(polar(r, c + psi(r)));
        }
        if rf < rb {
            pts.push(polar(rf, c + psi_b));
        }
    }
    pts
}

fn circle_at(pts: &[[f32; 2]], r: f32) -> Vec<[f32; 2]> {
    pts.iter()
        .map(|p| {
            let a = p[1].atan2(p[0]);
            [r * a.cos(), r * a.sin()]
        })
        .collect()
}

fn push_tri(m: &mut MeshData, p: [[f32; 3]; 3], normal: [f32; 3], uv: [[f32; 2]; 3]) {
    let (e1, e2) = (sub3(p[1], p[0]), sub3(p[2], p[0]));
    let n = cross3(e1, e2);
    // Skip slivers: points on one line, or two points as good as one, come
    // out of rounding facing either way.
    let shortest = dot3(e1, e1).min(dot3(e2, e2)).min(dot3(sub3(p[2], p[1]), sub3(p[2], p[1])));
    if shortest < 1e-8 || dot3(n, n) <= 1e-8 * dot3(e1, e1) * dot3(e2, e2) {
        return;
    }
    let base = m.vertices.len() as u32;
    for (pos, uv) in p.into_iter().zip(uv) {
        m.vertices.push(MeshVertex { pos, normal, uv });
    }
    m.indices.extend_from_slice(&[base, base + 1, base + 2]);
}

fn push_flat_quad(m: &mut MeshData, p: [[f32; 3]; 4], normal: [f32; 3]) {
    let uv = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    push_tri(m, [p[0], p[1], p[2]], normal, [uv[0], uv[1], uv[2]]);
    push_tri(m, [p[0], p[2], p[3]], normal, [uv[0], uv[2], uv[3]]);
}

/// A closed band between two counterclockwise outlines with matching points,
/// `z0..z1` deep: faces front and back, walls out and in.
fn push_band(m: &mut MeshData, outer: &[[f32; 2]], inner: &[[f32; 2]], z0: f32, z1: f32) {
    let n = outer.len();
    for k in 0..n {
        let k1 = (k + 1) % n;
        let (o0, o1, i0, i1) = (outer[k], outer[k1], inner[k], inner[k1]);
        let at = |p: [f32; 2], z: f32| [p[0], p[1], z];
        push_flat_quad(m, [at(i0, z1), at(o0, z1), at(o1, z1), at(i1, z1)], [0.0, 0.0, 1.0]);
        push_flat_quad(m, [at(i0, z0), at(i1, z0), at(o1, z0), at(o0, z0)], [0.0, 0.0, -1.0]);
        let e = [o1[0] - o0[0], o1[1] - o0[1]];
        if e[0] * e[0] + e[1] * e[1] > 1e-12 {
            let out = norm3([e[1], -e[0], 0.0]);
            push_flat_quad(m, [at(o0, z1), at(o0, z0), at(o1, z0), at(o1, z1)], out);
        }
        let e = [i1[0] - i0[0], i1[1] - i0[1]];
        if e[0] * e[0] + e[1] * e[1] > 1e-12 {
            let inward = norm3([-e[1], e[0], 0.0]);
            push_flat_quad(m, [at(i0, z1), at(i1, z1), at(i1, z0), at(i0, z0)], inward);
        }
    }
}

/// A box `size` across, centered `center` in a frame turned `angle` about Z.
fn push_box_z(m: &mut MeshData, angle: f32, center: [f32; 3], size: [f32; 3]) {
    let (s, c) = angle.sin_cos();
    let turn = |v: [f32; 3]| [c * v[0] - s * v[1], s * v[0] + c * v[1], v[2]];
    let unit = cube();
    let base = m.vertices.len() as u32;
    for v in unit.vertices {
        let p = [
            v.pos[0] * size[0] + center[0],
            v.pos[1] * size[1] + center[1],
            v.pos[2] * size[2] + center[2],
        ];
        m.vertices.push(MeshVertex { pos: turn(p), normal: turn(v.normal), uv: v.uv });
    }
    m.indices.extend(unit.indices.iter().map(|i| i + base));
}

/// Builds a [`GearSpec`]: a toothed rim, and either a solid web down to the
/// bore or a raised hub joined to the rim by spokes.
pub fn involute_gear(spec: GearSpec) -> MeshData {
    let mut m = MeshData::default();
    let teeth = spec.teeth.max(8);
    let rp = teeth as f32 * 0.5;
    let hz = spec.width.max(0.1) * 0.5;
    let profile = involute_profile(teeth);
    if spec.internal {
        // Mirrored about the pitch circle, the teeth point inward.
        let inner: Vec<[f32; 2]> = profile
            .iter()
            .map(|p| {
                let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
                let k = (2.0 * rp - r) / r;
                [p[0] * k, p[1] * k]
            })
            .collect();
        let outer = circle_at(&inner, rp + 3.5);
        push_band(&mut m, &outer, &inner, -hz, hz);
        return m;
    }
    let bore = GearSpec { teeth, ..spec }.bore();
    let rim_in = rp - 1.25 - (rp * 0.12).max(1.0);
    let hub = bore + (rp * 0.1).max(1.0);
    if spec.spokes == 0 || rim_in - hub < 2.0 {
        let inner = circle_at(&profile, bore);
        push_band(&mut m, &profile, &inner, -hz, hz);
        return m;
    }
    let inner = circle_at(&profile, rim_in);
    push_band(&mut m, &profile, &inner, -hz, hz);
    let ring: Vec<[f32; 2]> =
        (0..32).map(|i| (i as f32 / 32.0 * TAU).sin_cos()).map(|(s, c)| [c, s]).collect();
    let hub_out: Vec<[f32; 2]> = ring.iter().map(|p| [p[0] * hub, p[1] * hub]).collect();
    let hub_in: Vec<[f32; 2]> = ring.iter().map(|p| [p[0] * bore, p[1] * bore]).collect();
    push_band(&mut m, &hub_out, &hub_in, -hz * 1.3, hz * 1.3);
    let (r0, r1) = (hub - 0.3, rim_in + 0.3);
    let spoke_w = (rp * 0.09).max(0.8);
    for k in 0..spec.spokes {
        let a = (k as f32 + 0.5) / spec.spokes as f32 * TAU;
        push_box_z(&mut m, a, [0.5 * (r0 + r1), 0.0, 0.0], [r1 - r0, spoke_w, hz * 1.2]);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_layout_matches_struct_size() {
        assert_eq!(size_of::<MeshVertex>(), 32);
        assert_eq!(MeshVertex::LAYOUT.array_stride, 32);
    }

    #[test]
    fn all_builtin_primitives_are_valid_outward_ccw_manifolds() {
        let builtins = [
            MeshSource::Cube,
            MeshSource::Sphere,
            MeshSource::Cylinder,
            MeshSource::Torus,
            MeshSource::Cone,
            MeshSource::Octahedron,
            MeshSource::Icosahedron,
            MeshSource::HexPrism,
            MeshSource::Gear,
        ];
        for src in builtins {
            let m = src.build();
            m.validate().unwrap_or_else(|e| panic!("{src:?} invalid: {e}"));

            let mut max_r = 0.0f32;
            for (i, v) in m.vertices.iter().enumerate() {
                let n_len = (v.normal[0] * v.normal[0]
                    + v.normal[1] * v.normal[1]
                    + v.normal[2] * v.normal[2])
                    .sqrt();
                assert!((n_len - 1.0).abs() < 1e-3, "{src:?} vertex {i} non-unit normal {n_len}");
                let r = (v.pos[0] * v.pos[0] + v.pos[1] * v.pos[1] + v.pos[2] * v.pos[2]).sqrt();
                max_r = max_r.max(r);
            }
            assert!((0.45..=0.90).contains(&max_r), "{src:?} unexpected bounding radius {max_r}");

            let mut signed_vol = 0.0f32;
            for &[i0, i1, i2] in m.indices.as_chunks::<3>().0 {
                let va = m.vertices[i0 as usize];
                let vb = m.vertices[i1 as usize];
                let vc = m.vertices[i2 as usize];
                let fn_raw = cross3(sub3(vb.pos, va.pos), sub3(vc.pos, va.pos));
                let n_avg = [
                    va.normal[0] + vb.normal[0] + vc.normal[0],
                    va.normal[1] + vb.normal[1] + vc.normal[1],
                    va.normal[2] + vb.normal[2] + vc.normal[2],
                ];
                let area = dot3(fn_raw, fn_raw).sqrt();
                assert!(area > 1e-8, "{src:?} degenerate triangle with area {area}");
                assert!(
                    dot3(fn_raw, n_avg) > 0.0,
                    "{src:?} triangle has inward winding: fn={fn_raw:?}, n_avg={n_avg:?}"
                );
                signed_vol += dot3(va.pos, cross3(vb.pos, vc.pos)) / 6.0;
            }
            assert!(signed_vol > 0.0, "{src:?} non-positive signed enclosed volume {signed_vol}");
        }
    }

    #[test]
    fn involute_gears_are_valid_outward_closed_and_sized_by_module() {
        let specs = [
            GearSpec { teeth: 8, width: 3.0, spokes: 0, internal: false },
            GearSpec { teeth: 12, width: 4.0, spokes: 0, internal: false },
            GearSpec { teeth: 36, width: 4.0, spokes: 5, internal: false },
            GearSpec { teeth: 54, width: 4.0, spokes: 0, internal: true },
        ];
        for spec in specs {
            let m = MeshSource::Involute(spec).build();
            m.validate().unwrap_or_else(|e| panic!("{spec:?} invalid: {e}"));
            let rp = spec.teeth as f32 * 0.5;
            let mut signed_vol = 0.0f32;
            for &[i0, i1, i2] in m.indices.as_chunks::<3>().0 {
                let (a, b, c) =
                    (m.vertices[i0 as usize], m.vertices[i1 as usize], m.vertices[i2 as usize]);
                let fn_raw = cross3(sub3(b.pos, a.pos), sub3(c.pos, a.pos));
                let (e1, e2) = (sub3(b.pos, a.pos), sub3(c.pos, a.pos));
                let sliver = 1e-8 * dot3(e1, e1) * dot3(e2, e2);
                assert!(dot3(fn_raw, fn_raw) > sliver, "{spec:?} degenerate triangle");
                assert!(dot3(fn_raw, a.normal) > 0.0, "{spec:?} inward winding at {:?}", a.pos);
                signed_vol += dot3(a.pos, cross3(b.pos, c.pos)) / 6.0;
            }
            assert!(signed_vol > 0.0, "{spec:?} non-positive volume {signed_vol}");
            let radii =
                m.vertices.iter().map(|v| (v.pos[0] * v.pos[0] + v.pos[1] * v.pos[1]).sqrt());
            let (lo, hi) = radii.fold((f32::MAX, 0.0f32), |(lo, hi), r| (lo.min(r), hi.max(r)));
            if spec.internal {
                assert!((lo - (rp - 1.0)).abs() < 1e-3, "{spec:?} tooth tips at {lo}");
            } else {
                assert!((hi - (rp + 1.0)).abs() < 1e-3, "{spec:?} tooth tips at {hi}");
                assert!((lo - spec.bore()).abs() < 1e-2, "{spec:?} bore at {lo}");
            }
        }
    }
}
