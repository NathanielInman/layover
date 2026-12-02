// Conduit Run: glossy pipes laying themselves through a 3D lattice, turning on
// ball joints or rounded elbows, then draining away so a new run can start.
// Tier M: draw 0 is the straight runs (instanced cylinders), draw 1 the joints
// (instanced spheres). Every instance replays its pipe's walk from the round's
// seed, so nothing is stored between frames.
// After xscreensaver's Pipes (Marcelo F. Vianna, 1997).

// Instances per draw: up to PIPES pipes of SEGS runs each (see lib.rs).
const PIPES: u32 = 8u;
const SEGS: u32 = 64u;

// One round: pipes start STAGGER seconds apart, lay GROW cells a second,
// then drain from DRAIN on and leave the lattice dark before the next round.
const ROUND: f32 = 52.0;
const STAGGER: f32 = 3.6;
const GROW: f32 = 2.6;
const DRAIN: f32 = 46.0;
const DRAIN_SPAN: f32 = 2.6;
const DRAIN_STEP: f32 = 0.35;

// Chance a pipe keeps going straight at each cell.
const STRAIGHT: f32 = 0.55;
const RADIUS: f32 = 0.17;
const DEPTH: i32 = 7;

fn cr_hash(a: u32) -> u32 {
    let s = a * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn cr_rand(a: u32, b: u32, c: u32) -> f32 {
    return f32(cr_hash(a ^ cr_hash(b ^ cr_hash(c))) >> 8u) / 16777216.0;
}

// Lattice size: as tall and deep as DEPTH, as wide as the canvas allows.
fn cr_dims() -> vec3<i32> {
    let nx = clamp(i32(round(7.0 * aspect())), 8, 30);
    return vec3<i32>(nx, DEPTH, DEPTH);
}

// Pipes in a round: more on a wide canvas so the lattice fills evenly.
fn cr_pipes() -> u32 {
    return clamp(u32(round(1.9 * aspect() + 1.0)), 4u, PIPES);
}

// Directions 0..5: +x, -x, +y, -y, +z, -z.
fn cr_dir(d: u32) -> vec3<i32> {
    let s = select(-1, 1, (d & 1u) == 0u);
    let axis = d >> 1u;
    return vec3<i32>(
        select(0, s, axis == 0u),
        select(0, s, axis == 1u),
        select(0, s, axis == 2u),
    );
}

fn cr_inside(c: vec3<i32>, dims: vec3<i32>) -> bool {
    return all(c >= vec3<i32>(0)) && all(c < dims);
}

// The m-th (0..3) direction at right angles to `d`.
fn cr_turn(d: u32, m: u32) -> u32 {
    let axis = ((d >> 1u) + 1u + (m >> 1u)) % 3u;
    return axis * 2u + (m & 1u);
}

// Where the pipe heads out of `cell` at step `s`.
fn cr_choose(seed: u32, pipe: u32, s: u32, cell: vec3<i32>, d: u32, dims: vec3<i32>) -> u32 {
    let straight_ok = cr_inside(cell + cr_dir(d), dims);
    if (straight_ok && cr_rand(seed, pipe * 977u + 11u, s * 2u) < STRAIGHT) {
        return d;
    }
    let off = u32(cr_rand(seed, pipe * 977u + 11u, s * 2u + 1u) * 4.0);
    for (var m = 0u; m < 4u; m = m + 1u) {
        let c = cr_turn(d, (off + m) & 3u);
        if (cr_inside(cell + cr_dir(c), dims)) {
            return c;
        }
    }
    return select(d ^ 1u, d, straight_ok);
}

struct CrStep {
    cell: vec3<i32>,
    dir: u32,
    prev: u32,
};

// The pipe's cell at step `n`, the way it leaves and the way it came in.
fn cr_walk(seed: u32, pipe: u32, pipes: u32, n: u32, dims: vec3<i32>) -> CrStep {
    // Each pipe starts in its own slice of the width, in a shuffled order, so
    // the round fills evenly instead of sweeping from one side.
    let stride = select(3u, 5u, pipes % 3u == 0u);
    let slot = (pipe * stride + seed) % pipes;
    let slab = (f32(slot) + cr_rand(seed, pipe, 7001u)) / f32(pipes);
    var cell = vec3<i32>(
        clamp(i32(slab * f32(dims.x)), 0, dims.x - 1),
        i32(cr_rand(seed, pipe, 7002u) * f32(dims.y)),
        i32(cr_rand(seed, pipe, 7003u) * f32(dims.z)),
    );
    var d = cr_choose(seed, pipe, 0u, cell, u32(cr_rand(seed, pipe, 7004u) * 6.0) % 6u, dims);
    var prev = d;
    for (var s = 0u; s < n; s = s + 1u) {
        cell = cell + cr_dir(d);
        prev = d;
        d = cr_choose(seed, pipe, s + 1u, cell, d, dims);
    }
    return CrStep(cell, d, prev);
}

fn cr_center(cell: vec3<i32>, dims: vec3<i32>) -> vec3<f32> {
    return vec3<f32>(cell) - (vec3<f32>(dims) - vec3<f32>(1.0)) * 0.5;
}

// Eight RGB-balanced pipe colors; a round takes them in its own order.
fn cr_color(i: u32) -> vec3<f32> {
    switch (i & 7u) {
        case 0u: { return vec3<f32>(0.95, 0.30, 0.22); }
        case 1u: { return vec3<f32>(0.20, 0.78, 0.98); }
        case 2u: { return vec3<f32>(0.98, 0.72, 0.18); }
        case 3u: { return vec3<f32>(0.62, 0.36, 0.98); }
        case 4u: { return vec3<f32>(0.28, 0.88, 0.40); }
        case 5u: { return vec3<f32>(0.96, 0.38, 0.66); }
        case 6u: { return vec3<f32>(0.22, 0.90, 0.76); }
        default: { return vec3<f32>(0.40, 0.50, 1.00); }
    }
}

struct CrRound {
    seed: u32,
    phase: f32,
    ball: bool,
    hue: u32,
};

fn cr_round(t: f32) -> CrRound {
    let r = floor(t / ROUND);
    let seed = cr_hash(u32(r) * 2654435761u ^ u32(fract(g.seed) * 16777216.0));
    return CrRound(seed, t - r * ROUND, cr_rand(seed, 91u, 1u) < 0.5, cr_hash(seed ^ 77u));
}

// How much of pipe `pipe` is laid, in cells, and how full its bore still is.
fn cr_grown(rd: CrRound, pipe: u32) -> f32 {
    return max(rd.phase - f32(pipe) * STAGGER, 0.0) * GROW;
}

fn cr_drain(rd: CrRound, pipe: u32) -> f32 {
    let start = DRAIN + f32(pipe) * DRAIN_STEP;
    return 1.0 - smoothstep(start, start + DRAIN_SPAN, rd.phase);
}

fn mesh_camera(t: f32) -> MeshCamera {
    let yaw = 0.24 * sin(t * TAU / 71.0) + 0.09 * sin(t * TAU / 29.0 + 1.3);
    let pitch = 0.22 + 0.16 * sin(t * TAU / 47.0 + 0.6);
    // Stand back a little further on narrower canvases, where the lattice is
    // as tall but the frame is not as wide.
    let back = 2.5 * clamp(2.4 - aspect(), 0.0, 1.0);
    let dist = 23.5 + back + 1.6 * sin(t * TAU / 61.0 + 2.1);
    let eye = dist * vec3<f32>(sin(yaw) * cos(pitch), sin(pitch), cos(yaw) * cos(pitch));
    let look = vec3<f32>(0.9 * sin(t * TAU / 83.0), -0.7 + 0.3 * sin(t * TAU / 37.0), 0.0);
    var cam = mesh_camera_persp(eye, look, 0.42, 1.0, 80.0);
    cam.fog_density = 0.0005;
    // The key light swings slowly across the front, so a pipe lying along the
    // camera's drift still changes shade.
    let la = t * TAU / 53.0;
    cam.light_dir = normalize(vec3<f32>(0.70 * sin(la), 0.78, 0.50 + 0.18 * cos(la)));
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let pipe = inst / SEGS;
    let j = inst % SEGS;
    let pipes = cr_pipes();
    if (pipe >= pipes) {
        return mesh_instance_none();
    }
    let rd = cr_round(t);
    let grown = cr_grown(rd, pipe);
    let drain = cr_drain(rd, pipe);
    if (grown <= f32(j) || drain <= 0.0) {
        return mesh_instance_none();
    }
    let dims = cr_dims();
    let st = cr_walk(rd.seed, pipe, pipes, j, dims);
    let a = cr_center(st.cell, dims);
    // A slow pulse flows along each pipe from where it started.
    let flow = 0.74 + 0.26 * sin(TAU * (t / 6.5 - f32(j) * 0.17 - f32(pipe) * 0.31));
    let col = cr_color(pipe + rd.hue) * mix(0.55, 1.0, drain) * flow;
    let r = RADIUS * drain;

    if (draw == 0u) {
        let len = clamp(grown - f32(j), 0.0, 1.0);
        let b = a + vec3<f32>(cr_dir(st.dir)) * len;
        return mesh_material(mesh_instance_mat(mesh_from_to(a, b, r), col), 0.32, 0.12, 0.35, vec3<f32>(0.0));
    }

    // Joints: a cap where the pipe starts, a ball or a rounded elbow where it
    // turns, nothing where it runs straight on.
    var jr = 0.0;
    if (j == 0u) {
        jr = r * 1.35;
    } else if (st.dir != st.prev) {
        jr = select(r, r * 1.5, rd.ball);
    }
    if (jr <= 0.0) {
        return mesh_instance_none();
    }
    let joint = mesh_scale(vec3<f32>(2.0 * jr));
    return mesh_material(mesh_instance_mat(mesh_translate(a) * joint, col), 0.28, 0.12, 0.35, vec3<f32>(0.0));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}
