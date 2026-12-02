use super::*;
use crate::HACKS;

/// The GPU tests need an adapter (CI installs lavapipe). Skipping them is
/// for a machine without one, and never for CI, where a skipped wear test
/// would look like a passed one.
fn gpu() -> Option<Gpu> {
    crate::gpu::for_tests()
}

fn shipped() -> (CareSettings, Budget) {
    let care = Care::default();
    (CareSettings::from_config(&care), Budget::from_care(&care))
}

/// A small run on the G9 under the shipped care.
fn quick(gpu: &Gpu, hack: &'static Hack, seconds: u32) -> WearReport {
    let (care, budget) = shipped();
    let r = Run { size: [64, 18], ..Run::sparse(Desk::g9(), 1.0, seconds) };
    run(gpu, hack, &care, &budget, &r).unwrap()
}

/// Which hacks this process measures: `LAYOVER_WEAR_SHARD=i/n` takes every
/// n-th from the i-th (1 to n); everything without it.
fn shard(spec: Option<&str>) -> Vec<&'static Hack> {
    let (i, n) = match spec {
        None => (1, 1),
        Some(s) => s
            .split_once('/')
            .and_then(|(i, n)| Some((i.parse::<usize>().ok()?, n.parse::<usize>().ok()?)))
            .filter(|(i, n)| (1..=*n).contains(i))
            .unwrap_or_else(|| panic!("LAYOVER_WEAR_SHARD={s}: expected i/n with i from 1 to n")),
    };
    let hacks: Vec<_> = HACKS.iter().skip(i - 1).step_by(n).collect();
    assert!(!hacks.is_empty(), "shard {i}/{n} has no hacks: use fewer shards");
    hacks
}

#[test]
fn shards_cover_every_hack_once() {
    for n in 1..=12 {
        let mut ids: Vec<_> =
            (1..=n).flat_map(|i| shard(Some(&format!("{i}/{n}")))).map(|h| h.id).collect();
        ids.sort();
        let mut all: Vec<_> = HACKS.iter().map(|h| h.id).collect();
        all.sort();
        assert_eq!(ids, all, "{n} shards");
    }
    for bad in ["0/4", "5/4", "1", "a/b", "1/0", "200/200"] {
        assert!(std::panic::catch_unwind(|| shard(Some(bad))).is_err(), "{bad}");
    }
}

/// Rule five: every hack passes every run against the shipped budget.
/// `LAYOVER_WEAR_ONLY=id,id` narrows it while working on one.
#[test]
fn every_hack_passes_the_wear_test() {
    let Some(gpu) = gpu() else { return };
    let (care, budget) = shipped();
    let spec = std::env::var("LAYOVER_WEAR_SHARD").ok();
    let only = std::env::var("LAYOVER_WEAR_ONLY").unwrap_or_default();
    assert!(only.is_empty() || !crate::gpu::in_ci(), "LAYOVER_WEAR_ONLY skips hacks");
    let mut failed = Vec::new();
    let mut measured = 0;
    let began = std::time::Instant::now();
    for hack in shard(spec.as_deref()) {
        if !only.is_empty() && !only.split(',').any(|o| o == hack.id) {
            continue;
        }
        let hack_began = std::time::Instant::now();
        for r in ci_runs() {
            let report = run(&gpu, hack, &care, &budget, &r).unwrap();
            eprintln!("{}", report.summary());
            let f = report.failures(&budget);
            if !f.is_empty() {
                failed.push(format!(
                    "{} on {} {:?}: {}",
                    hack.id,
                    r.desk.name,
                    r.pace,
                    f.join("; ")
                ));
                eprintln!("FAILS {}", failed.last().unwrap());
            }
        }
        measured += 1;
        eprintln!("{}: took {:.1}s", hack.id, hack_began.elapsed().as_secs_f32());
    }
    eprintln!("{measured} hacks in {:.0}s on {}", began.elapsed().as_secs_f32(), gpu.describe());
    assert!(measured > 0, "nothing was measured");
    assert!(failed.is_empty(), "hacks broke rule one:\n{}", failed.join("\n"));
}

static STILL_HACK: Hack = Hack {
    id: "still",
    name: "Still",
    about: "A bright patch that never moves, like a clock left on screen.",
    text_heavy: false,
    hue_turn: false,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: None,
    pictures: None,
    source: "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { let on = step(1.6, p.x) * step(p.x, 2.0) * step(0.4, p.y) * step(p.y, 0.6); return vec3<f32>(on * 0.9); }",
};

/// Tier T: the library's first line in the dot font, left where it is.
static STILL_TEXT_HACK: Hack = Hack {
    id: "still-text",
    name: "Still Text",
    about: "A line of text that never moves, like a terminal left open.",
    text_heavy: true,
    hue_turn: false,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: None,
    pictures: None,
    source: r#"
fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let dot = 0.1;
    let q = vec2<f32>(p.x - 0.1, 0.85 - p.y) / dot;
    let k = u32(max(floor(q.x / 6.0), 0.0));
    let gl = txt_char(TEXT_CRAWL_FIRST, k);
    let on = txt_dots(gl, vec2<f32>(q.x - f32(k) * 6.0, q.y), 0.45, 1.0 / (g.target_size.y * dot));
    return vec3<f32>(on * 0.8 + 0.0 * f32(txt_rain_glyph(0.5)));
}
"#,
};

/// The same line scrolling past: it passes.
static SCROLLING_TEXT_HACK: Hack = Hack {
    id: "scrolling-text",
    name: "Scrolling Text",
    about: "A line of text sliding across the screen.",
    source: r#"
fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let dot = 0.1;
    let q = vec2<f32>(fract((p.x + t * 0.21) / 5.0) * 5.0 - 0.3, 0.85 - p.y) / dot;
    let k = u32(max(floor(q.x / 6.0), 0.0));
    let gl = txt_char(TEXT_CRAWL_FIRST, k);
    let on = txt_dots(gl, vec2<f32>(q.x - f32(k) * 6.0, q.y), 0.45, 1.0 / (g.target_size.y * dot));
    return vec3<f32>(on * 0.8);
}
"#,
    ..STILL_TEXT_HACK
};

static WHITE_HACK: Hack = Hack {
    id: "white",
    name: "White",
    about: "Every pixel full white, changing.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: None,
    pictures: None,
    source: "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return vec3<f32>(0.8 + 0.2 * sin(t * 3.0 + p.x * 40.0)); }",
};

static UNFADED_STATEFUL_HACK: Hack = Hack {
    id: "unfed-stateful",
    name: "Unfaded Stateful",
    about: "A stateful hack that paints a patch on frame 0 and never fades it.",
    text_heavy: false,
    hue_turn: false,
    board: false,
    raymarch: false,
    feedback: Some(crate::Feedback {
        fade_secs: 0.0,
        step_hz: 1.0,
        max_steps: 1,
        max_height: None,
        wrap: false,
    }),
    particles: None,
    lines: None,
    mesh: None,
    pictures: None,
    source: r#"
fn step_state(uv: vec2<f32>, p: vec2<f32>, _t: f32) -> vec4<f32> {
    if (g.frame < 0.5) {
        let on = step(1.6, p.x) * step(p.x, 2.0) * step(0.4, p.y) * step(p.y, 0.6);
        return vec4<f32>(vec3<f32>(on * 0.9), 1.0);
    }
    return state_faded(uv);
}
fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return state_sample(state_uv(p)).rgb;
}
"#,
};

static FADING_STATEFUL_HACK: Hack = Hack {
    id: "fading-stateful",
    name: "Fading Stateful",
    about: "A moving disc leaving a fading trail in state.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: Some(crate::Feedback {
        fade_secs: 3.0,
        step_hz: 1.0,
        max_steps: 1,
        max_height: None,
        wrap: false,
    }),
    particles: None,
    lines: None,
    mesh: None,
    pictures: None,
    source: r#"
fn step_state(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec4<f32> {
    let prev = state_faded(uv).rgb;
    let a = aspect();
    let c = vec2<f32>(a * (0.5 + 0.35 * sin(t * 0.7)), 0.5 + 0.32 * cos(t * 1.1));
    let m = disc(length(p - c), 0.14, 0.04);
    let col = 0.5 + 0.5 * cos(t * 0.9 + vec3<f32>(0.0, 2.094, 4.188));
    return vec4<f32>(max(prev, col * m), 1.0);
}
fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return state_sample(state_uv(p)).rgb;
}
"#,
};

static UNFADED_PARTICLE_HACK: Hack = Hack {
    id: "unfed-particle",
    name: "Unfaded Particle",
    about: "A compute particle hack that splats a still cluster on frame 0 and never fades it.",
    text_heavy: false,
    hue_turn: false,
    board: false,
    raymarch: false,
    feedback: Some(crate::Feedback {
        fade_secs: 0.0,
        step_hz: 1.0,
        max_steps: 1,
        max_height: None,
        wrap: false,
    }),
    particles: Some(crate::Particles { count: 256 }),
    lines: None,
    mesh: None,
    pictures: None,
    source: r#"
fn step_particle(idx: u32, _t: f32) {
    if (g.frame < 0.5) {
        let fx = f32(idx % 16u) / 15.0;
        let fy = f32(idx / 16u) / 15.0;
        let pos = vec2<f32>(1.65 + fx * 0.30, 0.40 + fy * 0.22);
        splat_point(pos, vec3<f32>(0.9), 1.0);
    }
}
fn resolve_state(uv: vec2<f32>, _p: vec2<f32>, _t: f32, splat: vec4<f32>) -> vec4<f32> {
    return clamp(state_faded(uv) + splat, vec4<f32>(0.0), vec4<f32>(1.0));
}
fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return state_sample(state_uv(p)).rgb;
}
"#,
};

static FADING_PARTICLE_HACK: Hack = Hack {
    id: "fading-particle",
    name: "Fading Particle",
    about: "Compute particles orbiting across the canvas and leaving fading trails.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: Some(crate::Feedback {
        fade_secs: 2.5,
        step_hz: 1.0,
        max_steps: 1,
        max_height: None,
        wrap: false,
    }),
    particles: Some(crate::Particles { count: 256 }),
    lines: None,
    mesh: None,
    pictures: None,
    source: r#"
fn step_particle(idx: u32, t: f32) {
    let fi = f32(idx);
    let a = aspect();
    let phase = fi * 0.02454369 + g.seed * TAU;
    let c = vec2<f32>(
        a * (0.5 + 0.38 * sin(t * 0.53 + phase)),
        0.5 + 0.34 * cos(t * 0.71 + phase * 1.7)
    );
    let col = 0.5 + 0.5 * cos(t * 0.4 + phase + vec3<f32>(0.0, 2.094, 4.188));
    splat_disc(c, 0.08, col * 0.85, 1.0, false);
}
fn resolve_state(uv: vec2<f32>, _p: vec2<f32>, _t: f32, splat: vec4<f32>) -> vec4<f32> {
    return clamp(state_faded(uv) + splat * 0.4, vec4<f32>(0.0), vec4<f32>(1.0));
}
fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return state_sample(state_uv(p)).rgb;
}
"#,
};

static STILL_LINE_HACK: Hack = Hack {
    id: "still-line",
    name: "Still Line",
    about: "A bright static segment that never moves.",
    text_heavy: false,
    hue_turn: false,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: Some(crate::Lines { count: 1, blend: crate::LineBlend::Alpha }),
    mesh: None,
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn shape(_idx: u32, _t: f32) -> Shape {
    return shape_segment(
        vec2<f32>(1.3, 0.5),
        vec2<f32>(2.2, 0.5),
        0.18,
        vec4<f32>(0.9, 0.9, 0.9, 1.0),
    );
}
"#,
};

static MOVING_LINE_HACK: Hack = Hack {
    id: "moving-line",
    name: "Moving Line",
    about: "Instanced lines, discs, rings, arcs, boxes and triangles sweeping across the canvas.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: Some(crate::Lines { count: 32, blend: crate::LineBlend::Max }),
    mesh: None,
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn shape(idx: u32, t: f32) -> Shape {
    let total = max(line_count(), 1u);
    let fi = f32(idx);
    let a = aspect();
    let ph = fi * 0.61803399 * TAU + g.seed * TAU;
    let c = vec2<f32>(
        a * (0.5 + 0.36 * sin(t * 0.45 + ph)),
        0.5 + 0.34 * cos(t * 0.63 + ph * 1.3),
    );
    let rgb_a = 0.5 + 0.45 * cos(t * 0.5 + ph + vec3<f32>(0.0, 2.094, 4.188));
    let rgb_b = 0.5 + 0.45 * cos(t * 0.5 + ph + 1.2 + vec3<f32>(0.0, 2.094, 4.188));
    let col_a = vec4<f32>(rgb_a, 1.0);
    let col_b = vec4<f32>(rgb_b, 1.0);

    if (idx >= total - 2u) {
        return shape_none();
    }
    if (idx < 10u) {
        let off = vec2<f32>(0.24 * cos(t * 0.7 + ph), 0.16 * sin(t * 0.9 + ph));
        return shape_glow(
            shape_segment_taper(c - off, c + off, 0.04, 0.08, col_a, col_b, 0.0),
            0.04,
            0.35,
        );
    }
    if (idx < 16u) {
        return shape_grad(shape_disc(c, 0.065, col_a, 0.04), col_b);
    }
    if (idx < 18u) {
        return shape_grad(shape_ring(c, 0.16, 0.045, col_a, 0.03), col_b);
    }
    if (idx < 20u) {
        return shape_arc(c, 0.17, 0.045, t * 0.9 + ph, 1.35, col_a, col_b, 0.03);
    }
    if (idx < 24u) {
        let stroke = select(0.0, 0.035, (idx & 1u) != 0u);
        return shape_grad(
            shape_box(c, vec2<f32>(0.09, 0.06), t * 0.8 + ph, 0.02, stroke, col_a, 0.03),
            col_b,
        );
    }
    if (idx < 28u) {
        let stroke = select(0.0, 0.035, (idx & 1u) != 0u);
        let ang = t * 0.75 + ph;
        let r = 0.09;
        let p0 = c + vec2<f32>(cos(ang), sin(ang)) * r;
        let p1 = c + vec2<f32>(cos(ang + 2.094), sin(ang + 2.094)) * r;
        let p2 = c + vec2<f32>(cos(ang + 4.188), sin(ang + 4.188)) * r;
        return shape_grad(shape_triangle(p0, p1, p2, stroke, col_a, 0.03), col_b);
    }
    let off = vec2<f32>(0.22 * sin(t * 0.8 + ph), 0.14 * cos(t * 0.6 + ph));
    return shape_glow(
        shape_grad(shape_segment(c - off, c + off, 0.055, col_a), col_b),
        0.04,
        0.4,
    );
}
"#,
};

static OVERDRIVEN_ADD_LINE_HACK: Hack = Hack {
    id: "overdriven-add-line",
    name: "Overdriven Add Line",
    about: "Overlapping additive lines held under the care limits.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: Some(crate::Lines { count: 40, blend: crate::LineBlend::Add }),
    mesh: None,
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn shape(idx: u32, t: f32) -> Shape {
    let fi = f32(idx);
    let a = aspect();
    let y = 0.25 + 0.5 * fract(0.13 * fi + t * 0.08);
    return shape_segment(
        vec2<f32>(0.2 * a, y),
        vec2<f32>(0.8 * a, y),
        0.16,
        vec4<f32>(0.95, 0.95, 0.95, 1.0),
    );
}
"#,
};

static HAIRLINE_LINE_HACK: Hack = Hack {
    id: "hairline-line",
    name: "Hairline Line",
    about: "Subpixel hairline segments retaining visibility under energy-conserving AA.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: Some(crate::Lines { count: 8, blend: crate::LineBlend::Alpha }),
    mesh: None,
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn shape(idx: u32, t: f32) -> Shape {
    let fi = f32(idx);
    let a = aspect();
    let y = fract(0.125 * fi + t * 0.23);
    return shape_segment(
        vec2<f32>(0.05 * a, y),
        vec2<f32>(0.95 * a, 1.0 - y),
        0.004,
        vec4<f32>(0.9, 0.85, 0.8, 1.0),
    );
}
"#,
};

static FEEDBACK_AND_LINE_HACK: Hack = Hack {
    id: "feedback-and-line",
    name: "Feedback And Line",
    about: "Combines Tier S feedback state with Tier L instanced lines.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: Some(crate::Feedback {
        fade_secs: 2.5,
        step_hz: 1.0,
        max_steps: 1,
        max_height: None,
        wrap: false,
    }),
    particles: None,
    lines: Some(crate::Lines { count: 8, blend: crate::LineBlend::Max }),
    mesh: None,
    pictures: None,
    source: r#"
fn step_state(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec4<f32> {
    let prev = state_faded(uv).rgb;
    let a = aspect();
    let c = vec2<f32>(a * (0.5 + 0.35 * sin(t * 0.7)), 0.5 + 0.3 * cos(t * 1.1));
    let m = disc(length(p - c), 0.14, 0.04);
    let col = 0.35 + 0.25 * cos(t * 0.8 + vec3<f32>(0.0, 2.094, 4.188));
    return vec4<f32>(max(prev, col * m), 1.0);
}
fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return state_sample(state_uv(p)).rgb;
}
fn shape(idx: u32, t: f32) -> Shape {
    let fi = f32(idx);
    let a = aspect();
    let ph = fi * 0.7854 + t * 0.8;
    let c = vec2<f32>(a * (0.5 + 0.35 * cos(ph)), 0.5 + 0.3 * sin(ph * 1.3));
    let col = vec4<f32>(0.5 + 0.4 * sin(t + fi + vec3<f32>(0.0, 2.094, 4.188)), 1.0);
    return shape_ring(c, 0.12, 0.04, col, 0.02);
}
"#,
};

static ZERO_LINES_HACK: Hack = Hack {
    id: "zero-lines",
    name: "Zero Lines",
    about: "Invalid zero-instance Tier L hack.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: Some(crate::Lines { count: 0, blend: crate::LineBlend::Alpha }),
    mesh: None,
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn shape(_idx: u32, _t: f32) -> Shape {
    return shape_none();
}
"#,
};

fn custom_tetrahedron() -> crate::MeshData {
    use crate::{MeshData, MeshVertex};
    let p = [[0.0f32, 0.5, 0.0], [-0.45, -0.35, 0.35], [0.45, -0.35, 0.35], [0.0, -0.35, -0.45]];
    let faces = [[0, 1, 2], [0, 2, 3], [0, 3, 1], [1, 3, 2]];
    let mut vertices = Vec::with_capacity(12);
    let mut indices = Vec::with_capacity(12);
    for [i0, i1, i2] in faces {
        let (a, b, c) = (p[i0], p[i1], p[i2]);
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
        let normal = [n[0] / l, n[1] / l, n[2] / l];
        let base = vertices.len() as u32;
        vertices.push(MeshVertex { pos: a, normal, uv: [0.0, 0.0] });
        vertices.push(MeshVertex { pos: b, normal, uv: [1.0, 0.0] });
        vertices.push(MeshVertex { pos: c, normal, uv: [0.5, 1.0] });
        indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
    MeshData { vertices, indices }
}

fn bad_custom_mesh() -> crate::MeshData {
    use crate::{MeshData, MeshVertex};
    MeshData {
        vertices: vec![MeshVertex { pos: [0.0; 3], normal: [0.0, 1.0, 0.0], uv: [0.0; 2] }],
        indices: vec![0, 1, 2],
    }
}

static STILL_MESH_DRAWS: &[crate::MeshDraw] =
    &[crate::MeshDraw { mesh: crate::MeshSource::Cube, instances: 1 }];

static STILL_MESH_HACK: Hack = Hack {
    id: "still-mesh",
    name: "Still Mesh",
    about: "A bright static 3D cube that never moves.",
    text_heavy: false,
    hue_turn: false,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: STILL_MESH_DRAWS, cull: crate::MeshCull::Back }),
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn mesh_camera(_t: f32) -> MeshCamera {
    return mesh_camera_persp(vec3<f32>(0.0, 0.0, 3.0), vec3<f32>(0.0), 0.9, 0.1, 20.0);
}
fn mesh_instance(_draw: u32, _inst: u32, _t: f32) -> MeshInstance {
    let inst = mesh_instance_trs(vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(1.1), vec3<f32>(0.9));
    return mesh_material(inst, 0.3, 0.1, 0.4, vec3<f32>(0.85));
}
"#,
};

static MOVING_MESH_DRAWS: &[crate::MeshDraw] = &[
    crate::MeshDraw { mesh: crate::MeshSource::Cube, instances: 6 },
    crate::MeshDraw { mesh: crate::MeshSource::Sphere, instances: 4 },
    crate::MeshDraw { mesh: crate::MeshSource::Cylinder, instances: 3 },
    crate::MeshDraw { mesh: crate::MeshSource::Torus, instances: 3 },
    crate::MeshDraw { mesh: crate::MeshSource::Gear, instances: 3 },
    crate::MeshDraw { mesh: crate::MeshSource::Custom(custom_tetrahedron), instances: 2 },
];

static MOVING_MESH_HACK: Hack = Hack {
    id: "moving-mesh",
    name: "Moving Mesh",
    about: "Orbiting, connected and tumbling 3D mesh primitives under depth testing.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: MOVING_MESH_DRAWS, cull: crate::MeshCull::Back }),
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn mesh_camera(t: f32) -> MeshCamera {
    let eye = vec3<f32>(0.35 * sin(t * 0.25), 0.25 * cos(t * 0.19), 3.2);
    return mesh_camera_persp(eye, vec3<f32>(0.0), 0.95, 0.1, 30.0);
}
fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (draw == 0u && inst + 1u == mesh_instance_count()) {
        return mesh_instance_none();
    }
    let id = f32(draw * 7u + inst);
    let ph = id * 0.91 + g.seed * TAU;
    let half_w = aspect() * 0.72;
    let pos = vec3<f32>(
        half_w * sin(t * 0.42 + ph),
        0.58 * cos(t * 0.57 + ph * 1.3),
        0.45 * sin(t * 0.36 - ph),
    );
    let col = 0.5 + 0.42 * cos(t * 0.45 + ph + vec3<f32>(0.0, 2.094, 4.188));
    if (draw == 2u) {
        let a = pos + vec3<f32>(0.22 * cos(t + ph), 0.18 * sin(t * 1.1 + ph), 0.0);
        let b = pos - vec3<f32>(0.22 * cos(t + ph), 0.18 * sin(t * 1.1 + ph), 0.0);
        return mesh_material(mesh_instance_mat(mesh_from_to(a, b, 0.07), col), 0.28, 0.35, 0.5, vec3<f32>(0.04));
    }
    let rot = vec3<f32>(t * 0.8 + ph, t * 1.1 - ph * 0.5, t * 0.6);
    let item = mesh_instance_trs(pos, rot, vec3<f32>(0.34), col);
    return mesh_material(item, 0.32, 0.30, 0.55, col * 0.05);
}
"#,
};

static DEPTH_OCCLUSION_DRAWS: &[crate::MeshDraw] = &[
    crate::MeshDraw { mesh: crate::MeshSource::Cube, instances: 1 },
    crate::MeshDraw { mesh: crate::MeshSource::Cube, instances: 1 },
];

static DEPTH_OCCLUSION_HACK: Hack = Hack {
    id: "depth-occlusion",
    name: "Depth Occlusion",
    about: "Draws a near green cube before a far red cube to test Z-buffering.",
    text_heavy: false,
    hue_turn: false,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: DEPTH_OCCLUSION_DRAWS, cull: crate::MeshCull::Back }),
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn mesh_camera(_t: f32) -> MeshCamera {
    return mesh_camera_ortho(vec3<f32>(0.0, 0.0, 5.0), vec3<f32>(0.0), 1.0, 0.5, 20.0);
}
fn mesh_instance(draw: u32, _inst: u32, _t: f32) -> MeshInstance {
    if (draw == 0u) {
        let near = mesh_instance_trs(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0), vec3<f32>(0.4), vec3<f32>(0.0));
        return mesh_material(near, 0.5, 0.0, 0.0, vec3<f32>(0.0, 0.9, 0.0));
    }
    let far = mesh_instance_trs(vec3<f32>(0.0, 0.0, -1.0), vec3<f32>(0.0), vec3<f32>(1.4), vec3<f32>(0.0));
    return mesh_material(far, 0.5, 0.0, 0.0, vec3<f32>(0.9, 0.0, 0.0));
}
"#,
};

static COMPOSED_MESH_DRAWS: &[crate::MeshDraw] =
    &[crate::MeshDraw { mesh: crate::MeshSource::Octahedron, instances: 6 }];

static FEEDBACK_MESH_AND_LINE_HACK: Hack = Hack {
    id: "feedback-mesh-line",
    name: "Feedback Mesh And Line",
    about: "Composes Tier S feedback, Tier M meshes and Tier L lines together.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: Some(crate::Feedback {
        fade_secs: 2.5,
        step_hz: 1.0,
        max_steps: 1,
        max_height: None,
        wrap: false,
    }),
    particles: None,
    lines: Some(crate::Lines { count: 6, blend: crate::LineBlend::Max }),
    mesh: Some(crate::Mesh { draws: COMPOSED_MESH_DRAWS, cull: crate::MeshCull::Back }),
    pictures: None,
    source: r#"
fn step_state(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec4<f32> {
    let prev = state_faded(uv).rgb;
    let a = aspect();
    let c = vec2<f32>(a * (0.5 + 0.35 * sin(t * 0.7)), 0.5 + 0.3 * cos(t * 1.1));
    let m = disc(length(p - c), 0.14, 0.04);
    let col = 0.35 + 0.25 * cos(t * 0.8 + vec3<f32>(0.0, 2.094, 4.188));
    return vec4<f32>(max(prev, col * m), 1.0);
}
fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return state_sample(state_uv(p)).rgb;
}
fn mesh_camera(_t: f32) -> MeshCamera {
    return mesh_camera_persp(vec3<f32>(0.0, 0.0, 3.2), vec3<f32>(0.0), 0.9, 0.1, 20.0);
}
fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    let ph = f32(inst) * 1.0472 + t * 0.65;
    let pos = vec3<f32>(aspect() * 0.6 * sin(ph), 0.55 * cos(ph * 1.3), 0.25 * cos(ph));
    let col = 0.5 + 0.4 * cos(t * 0.5 + ph + vec3<f32>(0.0, 2.094, 4.188));
    return mesh_instance_trs(pos, vec3<f32>(ph, ph * 0.7, 0.0), vec3<f32>(0.34), col);
}
fn shape(idx: u32, t: f32) -> Shape {
    let fi = f32(idx);
    let ph = fi * 1.0472 + t * 0.8;
    let c = vec2<f32>(aspect() * (0.5 + 0.35 * cos(ph)), 0.5 + 0.3 * sin(ph * 1.3));
    let col = vec4<f32>(0.5 + 0.4 * sin(t + fi + vec3<f32>(0.0, 2.094, 4.188)), 1.0);
    return shape_ring(c, 0.10, 0.035, col, 0.02);
}
"#,
};

static OVERDRIVEN_MESH_DRAWS: &[crate::MeshDraw] =
    &[crate::MeshDraw { mesh: crate::MeshSource::Cube, instances: 4 }];

static OVERDRIVEN_MESH_HACK: Hack = Hack {
    id: "overdriven-mesh",
    name: "Overdriven Mesh",
    about: "Large bright emissive cubes held under the care limits.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: OVERDRIVEN_MESH_DRAWS, cull: crate::MeshCull::None }),
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn mesh_camera(_t: f32) -> MeshCamera {
    return mesh_camera_ortho(vec3<f32>(0.0, 0.0, 5.0), vec3<f32>(0.0), 1.0, 0.5, 20.0);
}
fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    let off = (f32(inst) - 1.5) * 0.9 + 0.15 * sin(t + f32(inst));
    let m = mesh_instance_trs(vec3<f32>(off, 0.0, 0.0), vec3<f32>(t * 0.3), vec3<f32>(1.2), vec3<f32>(1.0));
    return mesh_material(m, 0.5, 0.0, 0.2, vec3<f32>(1.0));
}
"#,
};

static EMPTY_MESH_HACK: Hack = Hack {
    id: "empty-mesh",
    name: "Empty Mesh",
    about: "Invalid empty Tier M draw list.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: &[], cull: crate::MeshCull::Back }),
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> { return vec3<f32>(0.0); }
fn mesh_camera(_t: f32) -> MeshCamera { return mesh_camera_ortho(vec3<f32>(0.0, 0.0, 2.0), vec3<f32>(0.0), 1.0, 0.1, 10.0); }
fn mesh_instance(_draw: u32, _inst: u32, _t: f32) -> MeshInstance { return mesh_instance_none(); }
"#,
};

static ZERO_INSTANCES_MESH_DRAWS: &[crate::MeshDraw] =
    &[crate::MeshDraw { mesh: crate::MeshSource::Cube, instances: 0 }];

static ZERO_INSTANCES_MESH_HACK: Hack = Hack {
    id: "zero-inst-mesh",
    name: "Zero Instance Mesh",
    about: "Invalid Tier M draw with zero instances.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: ZERO_INSTANCES_MESH_DRAWS, cull: crate::MeshCull::Back }),
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> { return vec3<f32>(0.0); }
fn mesh_camera(_t: f32) -> MeshCamera { return mesh_camera_ortho(vec3<f32>(0.0, 0.0, 2.0), vec3<f32>(0.0), 1.0, 0.1, 10.0); }
fn mesh_instance(_draw: u32, _inst: u32, _t: f32) -> MeshInstance { return mesh_instance_none(); }
"#,
};

static BAD_CUSTOM_MESH_DRAWS: &[crate::MeshDraw] =
    &[crate::MeshDraw { mesh: crate::MeshSource::Custom(bad_custom_mesh), instances: 1 }];

static BAD_CUSTOM_MESH_HACK: Hack = Hack {
    id: "bad-custom-mesh",
    name: "Bad Custom Mesh",
    about: "Invalid Tier M custom geometry with out-of-bounds indices.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: BAD_CUSTOM_MESH_DRAWS, cull: crate::MeshCull::Back }),
    pictures: None,
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> { return vec3<f32>(0.0); }
fn mesh_camera(_t: f32) -> MeshCamera { return mesh_camera_ortho(vec3<f32>(0.0, 0.0, 2.0), vec3<f32>(0.0), 1.0, 0.1, 10.0); }
fn mesh_instance(_draw: u32, _inst: u32, _t: f32) -> MeshInstance { return mesh_instance_none(); }
"#,
};

const STILL_PICTURES: crate::Pictures =
    crate::Pictures { slots: 2, hold_secs: 3600.0, fade_secs: 0.0, fill: false };

static STILL_PICTURE_HACK: Hack = Hack {
    id: "still-picture",
    name: "Still Picture",
    about: "A test card shown whole and never moved, like a photo frame.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: None,
    pictures: Some(STILL_PICTURES),
    source: "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { let k = pic_newest(); let h = pic_contain(k); return pic(k, pic_uv(k, p, vec2<f32>(aspect() * 0.5, 0.5), h), h); }",
};

static DECAYING_PICTURE_HACK: Hack = Hack {
    id: "decaying-picture",
    name: "Decaying Picture",
    about: "Tier S state seeded from a picture and smeared downward as it fades.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: Some(crate::Feedback {
        fade_secs: 4.0,
        step_hz: 1.0,
        max_steps: 1,
        max_height: None,
        wrap: false,
    }),
    particles: None,
    lines: None,
    mesh: None,
    pictures: Some(crate::Pictures { slots: 2, hold_secs: 5.0, fade_secs: 0.0, fill: false }),
    source: r#"
fn step_state(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec4<f32> {
    let k = pic_newest();
    let fresh = pic_age(k, t) < 0.5;
    let h = pic_cover(k);
    let seed = pic(k, pic_uv(k, p, vec2<f32>(aspect() * 0.5, 0.5), h), h);
    let smeared = state_faded(uv + vec2<f32>(0.0, -0.02)).rgb;
    return vec4<f32>(select(smeared, seed, fresh), 1.0);
}
fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return state_sample(state_uv(p)).rgb;
}
"#,
};

static PICTURE_CARDS_HACK: Hack = Hack {
    id: "picture-cards",
    name: "Picture Cards",
    about: "Picture quads as instanced shapes over a picture background, filling every slot.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: Some(crate::Lines { count: 4, blend: crate::LineBlend::Alpha }),
    mesh: None,
    pictures: Some(crate::Pictures { slots: 4, hold_secs: 10.0, fade_secs: 1.0, fill: true }),
    source: r#"
fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest() - 3;
    let h = 0.5;
    let c = vec2<f32>(aspect() * 0.5 + 0.3 * sin(t), 0.5);
    return pic(k, pic_uv(k, p, c, h), h) * 0.5;
}
fn shape(idx: u32, t: f32) -> Shape {
    let c = vec2<f32>(0.4 + f32(idx) * 0.6 + 0.2 * sin(t), 0.5);
    let r = 0.1 * pic_aspect(pic_newest() - i32(idx));
    return shape_disc(c, r, vec4<f32>(0.4, 0.4, 0.4, 1.0), 0.0);
}
"#,
};

static PICTURE_MESH_DRAWS: &[crate::MeshDraw] =
    &[crate::MeshDraw { mesh: crate::MeshSource::Cube, instances: 4 }];

static PICTURE_MESH_HACK: Hack = Hack {
    id: "picture-mesh",
    name: "Picture Mesh",
    about: "Tumbling cubes, each wearing its own picture through mesh_surface.",
    text_heavy: false,
    hue_turn: true,
    board: false,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: Some(crate::Mesh { draws: PICTURE_MESH_DRAWS, cull: crate::MeshCull::Back }),
    pictures: Some(crate::Pictures { slots: 4, hold_secs: 8.0, fade_secs: 0.0, fill: true }),
    source: r#"
fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn mesh_camera(t: f32) -> MeshCamera {
    return mesh_camera_persp(vec3<f32>(0.0, 0.0, 3.2), vec3<f32>(0.0), 0.95, 0.1, 30.0);
}
fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let ph = f32(inst) * 1.7 + g.seed * TAU;
    let pos = vec3<f32>(aspect() * 0.6 * sin(t * 0.4 + ph), 0.5 * cos(t * 0.53 + ph), 0.0);
    let rot = vec3<f32>(t * 0.7 + ph, t * 0.9, t * 0.5);
    // The instance's picture rides in its color for mesh_surface to read.
    return mesh_instance_trs(pos, rot, vec3<f32>(0.4), vec3<f32>(f32(inst), 0.0, 0.0));
}
fn mesh_surface(in: MeshVsOut, cam: MeshCamera, front_facing: bool) -> vec4<f32> {
    let k = pic_newest() - i32(in.color_rough.x + 0.5);
    return vec4<f32>(pic(k, in.uv, 0.4), 1.0);
}
"#,
};

static BOARD_PICTURE_HACK: Hack = Hack {
    id: "board-picture",
    name: "Board Picture",
    about: "Invalid: pictures and the board share a group.",
    text_heavy: false,
    hue_turn: true,
    board: true,
    raymarch: false,
    feedback: None,
    particles: None,
    lines: None,
    mesh: None,
    pictures: Some(STILL_PICTURES),
    source: "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return vec3<f32>(0.0); }",
};

/// A picture left still is a photo frame: the dwell budget catches it.
#[test]
fn a_still_picture_fails_the_dwell_budget() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &STILL_PICTURE_HACK, 60);
    assert!(report.max_dwell_secs > budget.max_dwell_secs, "{}", report.summary());
    assert!(report.average > 0.02, "the test card is lit: {}", report.summary());
}

#[test]
fn picture_wear_is_deterministic_from_the_test_cards() {
    let Some(gpu) = gpu() else { return };
    let hack = crate::find("guards-lantern").unwrap();
    let a = quick(&gpu, hack, 100);
    let b = quick(&gpu, hack, 100);
    assert_eq!(a.heat, b.heat);
    assert!(a.average > 0.002, "{}", a.summary());
}

#[test]
fn pictures_compose_with_feedback_lines_meshes_and_full_slots() {
    let Some(gpu) = gpu() else { return };
    let (care, budget) = shipped();
    let r = quick(&gpu, &DECAYING_PICTURE_HACK, 30);
    assert!(r.failures(&budget).is_empty(), "{}", r.summary());
    assert!(r.average > 0.002, "{}", r.summary());
    let r = quick(&gpu, &PICTURE_CARDS_HACK, 30);
    assert!(r.average > 0.002, "{}", r.summary());
    let r = quick(&gpu, &PICTURE_MESH_HACK, 30);
    assert!(r.failures(&budget).is_empty(), "{}", r.summary());
    assert!(r.average > 0.002, "{}", r.summary());
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, care);
    assert!(renderer.prepare(&BOARD_PICTURE_HACK).is_err());
}

/// The test catches what it exists to catch.
#[test]
fn a_still_patch_fails_the_dwell_budget() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &STILL_HACK, 60);
    assert!(report.max_dwell_secs > budget.max_dwell_secs, "{}", report.summary());
    assert!(!report.failures(&budget).is_empty());
}

/// A plain hack drawing `source`, for the patterns below.
const fn plain(id: &'static str, source: &'static str) -> Hack {
    Hack {
        id,
        name: "Plain",
        about: "A pattern the wear test has to judge.",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source,
    }
}

// Four stills the test once passed: one lit channel at a time is dim as a
// mean of three, the limiter dims a lit frame, and a blink is not a dwell.

/// Pure red, green and blue bars.
static BARS_HACK: Hack = plain(
    "bars",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { let i = i32(floor(p.x * 3.0 / aspect())); return vec3<f32>(vec3<i32>(0, 1, 2) == vec3<i32>(i)); }",
);

/// A 44% grey rectangle.
static GREY_HACK: Hack = plain(
    "grey",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { let on = step(1.2, p.x) * step(p.x, 2.4) * step(0.3, p.y) * step(p.y, 0.7); return vec3<f32>(0.44 * on); }",
);

/// Dim grey over 70% of the frame.
static DIM_FRAME_HACK: Hack = plain(
    "dim-frame",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return vec3<f32>(0.45 * step(p.x, 0.7 * aspect())); }",
);

/// A whole frame, which the limiter dims the most.
static WHITE_FRAME_HACK: Hack =
    plain("white-frame", "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return vec3<f32>(1.0); }");

/// A patch on for two seconds and off for one, always in the same place.
static BLINK_HACK: Hack = plain(
    "blink",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { let on = step(1.6, p.x) * step(p.x, 2.0) * step(0.4, p.y) * step(p.y, 0.6) * step(fract(t / 3.0), 0.667); return vec3<f32>(0.9 * on); }",
);

/// Crosses back and forth once a second: at whole seconds it looks still.
static SECOND_HAND_HACK: Hack = plain(
    "second-hand",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return vec3<f32>(0.5 + 0.5 * sin(p.x * 9.0 - t * TAU)) * 0.3; }",
);

/// The whole frame eight times a second.
static STROBE_HACK: Hack = plain(
    "strobe",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return vec3<f32>(step(fract(t * 8.0), 0.5)); }",
);

/// A lamp a third of the height across, eight times a second: too small to
/// move an output's average.
static LAMP_STROBE_HACK: Hack = plain(
    "lamp-strobe",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { let d = length(p - vec2<f32>(1.0, 0.5)); return vec3<f32>(step(fract(t * 8.0), 0.5) * step(d, 0.12)); }",
);

/// One output of two lit, changing every second.
static HALF_HACK: Hack = plain(
    "half",
    "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { let lit = hash21(floor(p * 8.0) + floor(t)) * step(p.x, aspect() * 0.5); return vec3<f32>(0.2, 1.0, 0.3) * lit; }",
);

#[test]
fn stills_fail_the_dwell_budget_however_the_light_is_split() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    for hack in [&BARS_HACK, &GREY_HACK, &DIM_FRAME_HACK, &WHITE_FRAME_HACK] {
        let report = quick(&gpu, hack, 60);
        assert!(report.max_dwell_secs > budget.max_dwell_secs, "{}", report.summary());
        assert!(!report.failures(&budget).is_empty());
    }
}

#[test]
fn a_place_lit_again_and_again_fails() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &BLINK_HACK, EVEN_SECS);
    let f = report.failures(&budget);
    assert!(f.iter().any(|f| f.contains("again and again")), "{}: {f:?}", report.summary());
    assert!(report.max_dwell_secs <= budget.max_dwell_secs, "{}", report.summary());
}

#[test]
fn something_that_repeats_every_second_is_not_still() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &SECOND_HAND_HACK, 120);
    assert!(report.max_dwell_secs <= budget.max_dwell_secs, "{}", report.summary());
}

#[test]
fn strobes_fail_and_slow_changes_do_not() {
    let Some(gpu) = gpu() else { return };
    let (care, budget) = shipped();
    let live = |hack| {
        let r = Run { size: [160, 45], ..Run::live(Desk::g9(), 1.0, 6) };
        run(&gpu, hack, &care, &budget, &r).unwrap()
    };
    let whole = live(&STROBE_HACK);
    assert!(whole.jump > MAX_JUMP, "{}", whole.summary());
    assert!(!whole.failures(&budget).is_empty());
    let lamp = live(&LAMP_STROBE_HACK);
    assert!(lamp.flashes > flash::ALLOWED, "{}", lamp.summary());
    assert!(lamp.jump <= MAX_JUMP, "{}", lamp.summary());
    assert!(!lamp.failures(&budget).is_empty());
    let calm = live(crate::find("frost-aurora").unwrap());
    assert!(calm.failures(&budget).is_empty(), "{}", calm.summary());
}

/// The limiter holds each output of a pair, in every frame, with the hue
/// turned to where it adds the most light.
#[test]
fn no_frame_is_over_the_limit_on_either_output() {
    let Some(gpu) = gpu() else { return };
    let (care, budget) = shipped();
    for start in [0.0, 1.5, 3.0] {
        let r = Run { size: [256, 72], ..Run::live(Desk::g9(), 1.0, 5) }.seeded(0.2, start);
        for hack in [&HALF_HACK, &WHITE_HACK, &STROBE_HACK] {
            let report = run(&gpu, hack, &care, &budget, &r).unwrap();
            assert!(
                report.frame_average <= budget.max_average + AVERAGE_SLACK,
                "{}",
                report.summary()
            );
            assert!(report.frame_average > budget.max_average * 0.6, "{}", report.summary());
        }
    }
}

#[test]
fn a_canvas_past_the_gpus_textures_is_drawn_smaller() {
    let Some(gpu) = gpu() else { return };
    let (care, _) = shipped();
    let max = gpu.device.limits().max_texture_dimension_2d;
    assert!(max >= 8192, "{max}");
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, care);
    renderer.resize([99_120.0, 120.0], [99_120, 120]);
    let hack = crate::find("starfield").unwrap();
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    renderer
        .draw_canvas(&mut enc, &Frame { hack, t: 1.0, phase: 0.0, dt: 0.03, seed: 0.1 })
        .unwrap();
    gpu.queue.submit(Some(enc.finish()));
}

#[test]
fn a_hack_that_does_not_build_is_an_error_and_the_next_one_draws() {
    let Some(gpu) = gpu() else { return };
    static NOT_WGSL: Hack =
        plain("not-wgsl", "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return");
    static WRONG_TYPE: Hack =
        plain("wrong-type", "fn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return t; }");
    // Parses, then asks the pipeline for a group its layout does not have.
    static NO_SUCH_GROUP: Hack = plain(
        "no-such-group",
        "@group(3) @binding(7) var<uniform> extra: vec4<f32>;\nfn hack(p: vec2<f32>, t: f32) -> vec3<f32> { return extra.rgb; }",
    );
    let (care, _) = shipped();
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, care);
    renderer.resize([64.0, 36.0], [64, 36]);
    for hack in [&NOT_WGSL, &WRONG_TYPE, &NO_SUCH_GROUP] {
        let e = renderer.prepare(hack).unwrap_err().to_string();
        assert!(e.contains(hack.id), "{e}");
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        let frame = |hack| Frame { hack, t: 1.0, phase: 0.0, dt: 0.03, seed: 0.1 };
        assert!(renderer.draw_canvas(&mut enc, &frame(hack)).is_err());
        renderer.draw_canvas(&mut enc, &frame(crate::find("starfield").unwrap())).unwrap();
        gpu.queue.submit(Some(enc.finish()));
    }
}

#[test]
fn keys_change_with_the_hack_and_the_care_it_answers_to() {
    let care = Care::default();
    let a = crate::find("starfield").unwrap();
    assert_eq!(key(a, &care), key(a, &care));
    let mut ids: Vec<_> = HACKS.iter().map(|h| key(h, &care)).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), HACKS.len());
    assert_ne!(key(a, &care), key(a, &Care { max_average: 0.2, ..Care::default() }));
    assert_ne!(
        key(a, &care),
        key(a, &Care { max_dwell: layover_core::span::Dur::secs(30), ..Care::default() })
    );
    // How long a hack is up does not change what it measures.
    assert_eq!(
        key(a, &care),
        key(a, &Care { rotate: layover_core::span::Dur::mins(3), ..Care::default() })
    );
}

#[test]
fn text_hacks_get_the_font_and_still_text_fails_the_dwell_budget() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let still = quick(&gpu, &STILL_TEXT_HACK, 60);
    assert!(still.average > 0.002, "the text lights something: {}", still.summary());
    assert!(still.max_dwell_secs > budget.max_dwell_secs, "{}", still.summary());
    let moving = quick(&gpu, &SCROLLING_TEXT_HACK, 120);
    assert!(moving.failures(&budget).is_empty(), "{}", moving.summary());
    assert!(moving.average > 0.002, "{}", moving.summary());
}

#[test]
fn a_stateful_hack_that_never_fades_fails_wear() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &UNFADED_STATEFUL_HACK, 60);
    assert!(report.max_dwell_secs > budget.max_dwell_secs, "{}", report.summary());
    assert!(!report.failures(&budget).is_empty());
}

#[test]
fn a_fading_stateful_hack_passes_wear() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &FADING_STATEFUL_HACK, 120);
    assert!(report.failures(&budget).is_empty(), "{}", report.summary());
    assert!(report.average > 0.002, "{}", report.summary());
}

#[test]
fn stateful_wear_is_deterministic_from_seed() {
    let Some(gpu) = gpu() else { return };
    let a = quick(&gpu, &FADING_STATEFUL_HACK, 20);
    let b = quick(&gpu, &FADING_STATEFUL_HACK, 20);
    assert_eq!(a.average, b.average);
    assert_eq!(a.max_dwell_secs, b.max_dwell_secs);
    assert_eq!(a.hot_spot, b.hot_spot);
    assert_eq!(a.peak, b.peak);
}

#[test]
fn an_unfaded_particle_hack_fails_wear() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &UNFADED_PARTICLE_HACK, 60);
    assert!(report.max_dwell_secs > budget.max_dwell_secs, "{}", report.summary());
    assert!(!report.failures(&budget).is_empty());
}

#[test]
fn a_fading_particle_hack_passes_wear() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &FADING_PARTICLE_HACK, 120);
    assert!(report.failures(&budget).is_empty(), "{}", report.summary());
    assert!(report.average > 0.002, "{}", report.summary());
}

#[test]
fn particle_wear_is_deterministic_from_seed() {
    let Some(gpu) = gpu() else { return };
    let a = quick(&gpu, &FADING_PARTICLE_HACK, 20);
    let b = quick(&gpu, &FADING_PARTICLE_HACK, 20);
    assert_eq!(a.average, b.average);
    assert_eq!(a.max_dwell_secs, b.max_dwell_secs);
    assert_eq!(a.hot_spot, b.hot_spot);
    assert_eq!(a.peak, b.peak);
}

#[test]
fn a_still_line_hack_fails_the_dwell_budget() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &STILL_LINE_HACK, 60);
    assert!(report.max_dwell_secs > budget.max_dwell_secs, "{}", report.summary());
    assert!(!report.failures(&budget).is_empty());
}

#[test]
fn a_moving_line_hack_passes_wear() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &MOVING_LINE_HACK, 120);
    assert!(report.failures(&budget).is_empty(), "{}", report.summary());
    assert!(report.average > 0.002, "{}", report.summary());
}

#[test]
fn line_wear_is_deterministic_from_seed() {
    let Some(gpu) = gpu() else { return };
    let a = quick(&gpu, &MOVING_LINE_HACK, 20);
    let b = quick(&gpu, &MOVING_LINE_HACK, 20);
    assert_eq!(a.average, b.average);
    assert_eq!(a.max_dwell_secs, b.max_dwell_secs);
    assert_eq!(a.hot_spot, b.hot_spot);
    assert_eq!(a.peak, b.peak);
}

#[test]
fn line_blend_modes_respect_care_limits_and_hairline_energy() {
    let Some(gpu) = gpu() else { return };
    let (care, budget) = shipped();

    let overdriven = quick(&gpu, &OVERDRIVEN_ADD_LINE_HACK, 30);
    assert!(overdriven.peak <= budget.max_drive + 1.0 / 255.0, "{}", overdriven.summary());
    assert!(overdriven.average <= budget.max_average + 0.01, "{}", overdriven.summary());

    let hairline = quick(&gpu, &HAIRLINE_LINE_HACK, 20);
    assert!(hairline.average > 0.0005, "{}", hairline.summary());

    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, care);
    assert!(renderer.prepare(&ZERO_LINES_HACK).is_err());
}

#[test]
fn line_and_feedback_compose_together() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &FEEDBACK_AND_LINE_HACK, 20);
    assert!(report.failures(&budget).is_empty(), "{}", report.summary());
    assert!(report.average > 0.002, "{}", report.summary());
}

/// The limiter and the caps hold a full-white hack to the budget.
#[test]
fn the_care_pass_holds_white_to_the_limits() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &WHITE_HACK, 30);
    assert!(report.peak <= budget.max_drive + 1.0 / 255.0, "{}", report.summary());
    assert!(report.average <= budget.max_average + 0.01, "{}", report.summary());
}

#[test]
fn hue_turn_keeps_the_level() {
    // r + g + b is unchanged by the turn, so the limiter never sees it.
    let c = [0.8f32, 0.2, 0.1];
    let k = 1.0 / 3.0f32.sqrt();
    let a = 1.1f32;
    let dot = (c[0] + c[1] + c[2]) * k;
    let cross = [k * (c[2] - c[1]), k * (c[0] - c[2]), k * (c[1] - c[0])];
    let turned: Vec<f32> =
        (0..3).map(|i| c[i] * a.cos() + cross[i] * a.sin() + k * dot * (1.0 - a.cos())).collect();
    let before: f32 = c.iter().sum();
    let after: f32 = turned.iter().sum();
    assert!((before - after).abs() < 1e-5);
}

#[test]
fn a_still_mesh_hack_fails_the_dwell_budget() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &STILL_MESH_HACK, 60);
    assert!(report.max_dwell_secs > budget.max_dwell_secs, "{}", report.summary());
    assert!(!report.failures(&budget).is_empty());
}

#[test]
fn a_moving_mesh_hack_passes_wear() {
    let Some(gpu) = gpu() else { return };
    let (_, budget) = shipped();
    let report = quick(&gpu, &MOVING_MESH_HACK, 120);
    assert!(report.failures(&budget).is_empty(), "{}", report.summary());
    assert!(report.average > 0.002, "{}", report.summary());
}

#[test]
fn mesh_wear_is_deterministic_from_seed() {
    let Some(gpu) = gpu() else { return };
    let a = quick(&gpu, &MOVING_MESH_HACK, 20);
    let b = quick(&gpu, &MOVING_MESH_HACK, 20);
    assert_eq!(a.average, b.average);
    assert_eq!(a.max_dwell_secs, b.max_dwell_secs);
    assert_eq!(a.hot_spot, b.hot_spot);
    assert_eq!(a.peak, b.peak);
}

#[test]
fn mesh_depth_buffer_occludes_far_geometry_behind_near_geometry() {
    let Some(gpu) = gpu() else { return };
    let care = CareSettings {
        drive: 1.0,
        max_average: 1.0,
        white: 1.0,
        orbit_secs: None,
        hue_cycle_secs: None,
    };
    let size = [64u32, 64u32];
    let canvas = [64.0f32, 64.0f32];
    let device = &gpu.device;
    let mut renderer = Renderer::new(device, &gpu.queue, care);
    renderer.resize(canvas, size);
    renderer.reset_limiter();
    renderer.reset_state();
    renderer.prepare(&DEPTH_OCCLUSION_HACK).unwrap();

    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth_test"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let row = (size[0] * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("depth_readback"),
        size: (row * size[1]) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let place = Placement { rect: [0.0, 0.0, canvas[0], canvas[1]], px: size };
    let frame =
        Frame { hack: &DEPTH_OCCLUSION_HACK, t: 0.0, phase: 0.0, dt: 1.0 / 60.0, seed: 0.0 };
    let mut enc = device.create_command_encoder(&Default::default());
    renderer.draw_canvas(&mut enc, &frame).unwrap();
    renderer.draw_output(&mut enc, 0, &view, format, &place, 1.0).unwrap();
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(size[1]),
            },
        },
        wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
    );
    gpu.queue.submit(Some(enc.finish()));
    readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("map depth readback"));
    device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();

    let bytes = readback.get_mapped_range(..).unwrap();
    let px_at = |x: u32, y: u32| -> [u8; 3] {
        let off = y as usize * row as usize + x as usize * 4;
        [bytes[off], bytes[off + 1], bytes[off + 2]]
    };
    let center = px_at(32, 32);
    let outer = px_at(46, 32);
    assert!(
        center[1] > 100 && center[1] > center[0].saturating_mul(3),
        "expected near green cube at center, got {center:?}"
    );
    assert!(
        outer[0] > 100 && outer[0] > outer[1].saturating_mul(3),
        "expected far red cube outside near cube, got {outer:?}"
    );
}

#[test]
fn mesh_composes_with_feedback_and_lines_and_validates_bad_specs() {
    let Some(gpu) = gpu() else { return };
    let (care, budget) = shipped();

    let composed = quick(&gpu, &FEEDBACK_MESH_AND_LINE_HACK, 20);
    assert!(composed.failures(&budget).is_empty(), "{}", composed.summary());
    assert!(composed.average > 0.002, "{}", composed.summary());

    let overdriven = quick(&gpu, &OVERDRIVEN_MESH_HACK, 30);
    assert!(overdriven.peak <= budget.max_drive + 1.0 / 255.0, "{}", overdriven.summary());
    assert!(overdriven.average <= budget.max_average + 0.01, "{}", overdriven.summary());

    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, care);
    assert!(renderer.prepare(&EMPTY_MESH_HACK).is_err());
    assert!(renderer.prepare(&ZERO_INSTANCES_MESH_HACK).is_err());
    assert!(renderer.prepare(&BAD_CUSTOM_MESH_HACK).is_err());
}
