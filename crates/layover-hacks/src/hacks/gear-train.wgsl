// Gear Train: involute spur gears meshing tooth to tooth in an open trio, a
// planetary set turning inside its ring and a compound reduction train that
// steps between two planes, tumbling slowly while the whole works drifts
// across the dark under a turning key light.
// After xscreensaver's Gears (Jamie Zawinski, 2007, after Brian Paul's glxgears).

const CHAPTER_SECS: f32 = 48.0;
const FADE_SECS: f32 = 3.5;
const MAX_GEARS: u32 = 6u;
const CHAPTERS: u32 = 3u;

// Draw indices, in the order lib.rs lists them.
const D12: u32 = 0u;
const D18: u32 = 1u;
const D24: u32 = 2u;
const D36: u32 = 3u;
const DRING: u32 = 4u;
const DAXLE: u32 = 5u;

// Face width in modules (lib.rs builds every gear this wide) and the gap
// between the two planes of a compound train.
const WIDTH: f32 = 4.0;
const PLANE: f32 = 6.5;

fn teeth_of(d: u32) -> f32 {
    switch d {
        case 0u: { return 12.0; }
        case 1u: { return 18.0; }
        case 2u: { return 24.0; }
        case 3u: { return 36.0; }
        default: { return 54.0; }
    }
}

// The bore radius `GearSpec::bore` gives, so axles fill it.
fn bore_of(d: u32) -> f32 {
    return max(teeth_of(d) * 0.09, 0.7);
}

struct Gear {
    draw: u32,
    center: vec2<f32>,
    z: f32,
    angle: f32,
    tone: u32,
    // Axle span along z; an empty span draws no axle.
    axle: vec2<f32>,
};

struct GearSet {
    gears: array<Gear, MAX_GEARS>,
    count: u32,
    kind: u32,
    palette: u32,
    env: f32,
    xform: mat4x4<f32>,
};

fn gear_root(draw: u32, center: vec2<f32>, z: f32, angle: f32, tone: u32) -> Gear {
    return Gear(draw, center, z, angle, tone, vec2<f32>(z - WIDTH, z + WIDTH));
}

// A gear meshing with `parent`, its center `beta` round from the parent's:
// a tooth of one sits in a gap of the other on the line of centers, and the
// pitch circles roll without slipping.
fn gear_meshing(parent: Gear, draw: u32, beta: f32, tone: u32) -> Gear {
    let np = teeth_of(parent.draw);
    let nc = teeth_of(draw);
    let center = parent.center + 0.5 * (np + nc) * vec2<f32>(cos(beta), sin(beta));
    let angle = beta + PI + PI / nc - (np / nc) * (parent.angle - beta);
    return gear_root(draw, center, parent.z, angle, tone);
}

// A second gear keyed to `parent`'s shaft, one plane over.
fn gear_on_axle(parent: Gear, draw: u32, z: f32, tone: u32) -> Gear {
    var g = gear_root(draw, parent.center, z, parent.angle + 0.37, tone);
    g.axle = vec2<f32>(min(parent.axle.x, z - WIDTH), max(parent.axle.y, z + WIDTH));
    return g;
}

fn no_gear() -> Gear {
    return Gear(DAXLE, vec2<f32>(0.0), 0.0, 0.0, 0u, vec2<f32>(0.0));
}

fn chapter_of(t: f32) -> u32 {
    return u32(floor(max(t, 0.0) / CHAPTER_SECS)) + u32(g.seed * 7.0);
}

fn chapter_env(t: f32) -> f32 {
    let local = max(t, 0.0) - floor(max(t, 0.0) / CHAPTER_SECS) * CHAPTER_SECS;
    return smoothstep(0.0, FADE_SECS, local) * smoothstep(0.0, FADE_SECS, CHAPTER_SECS - local);
}

fn gear_set(t: f32) -> GearSet {
    var s: GearSet;
    for (var i = 0u; i < MAX_GEARS; i++) {
        s.gears[i] = no_gear();
    }
    let ch = chapter_of(t);
    s.kind = ch % CHAPTERS;
    s.palette = (ch / CHAPTERS) % 3u;
    s.env = chapter_env(t);
    // Each round of chapters turns the other way and lays out mirrored.
    let flip = select(1.0, -1.0, ((ch / CHAPTERS) & 1u) == 1u);
    let w = 0.30 * flip;
    let spin = w * t;

    if (s.kind == 0u) {
        // An open trio and a follower, after the classic three gears.
        s.gears[0] = gear_root(D36, vec2<f32>(0.0), 0.0, spin, 0u);
        s.gears[1] = gear_meshing(s.gears[0], D24, -0.30, 1u);
        s.gears[2] = gear_meshing(s.gears[0], D12, 2.25, 2u);
        s.gears[3] = gear_meshing(s.gears[1], D18, 0.95, 3u);
        s.count = 4u;
    } else if (s.kind == 1u) {
        // A planetary set: the ring creeps back, the carrier walks three
        // planets round and the sun runs fast in the middle.
        let ring = teeth_of(DRING);
        let sun = teeth_of(D18);
        let planet = teeth_of(D18);
        let carrier = spin * 0.45;
        let ring_angle = -0.35 * carrier;
        s.gears[0] = gear_root(DRING, vec2<f32>(0.0), 0.0, ring_angle, 0u);
        s.gears[0].axle = vec2<f32>(0.0);
        for (var k = 0u; k < 3u; k++) {
            let beta = carrier + f32(k) * TAU / 3.0;
            let center = 0.5 * (sun + planet) * vec2<f32>(cos(beta), sin(beta));
            // Rolling inside the ring: a planet's gap faces a ring tooth on
            // the line of centers.
            let angle = beta + PI / planet + (ring / planet) * (ring_angle - beta);
            s.gears[1u + k] = gear_root(D18, center, 0.0, angle, 1u);
        }
        // The sun meshes with the first planet; the other two agree because
        // (ring + sun) divides by three.
        let p0 = s.gears[1];
        let to_sun = carrier + PI;
        let sun_angle = to_sun + PI + PI / sun - (planet / sun) * (p0.angle - to_sun);
        s.gears[4] = gear_root(D18, vec2<f32>(0.0), 0.0, sun_angle, 2u);
        s.count = 5u;
    } else {
        // A compound reduction train stepping between two planes.
        s.gears[0] = gear_root(D24, vec2<f32>(0.0), 0.0, spin, 0u);
        s.gears[1] = gear_meshing(s.gears[0], D12, 0.40, 1u);
        s.gears[2] = gear_on_axle(s.gears[1], D36, -PLANE, 2u);
        s.gears[1].axle = vec2<f32>(0.0);
        s.gears[3] = gear_meshing(s.gears[2], D24, -0.55, 3u);
        s.gears[4] = gear_on_axle(s.gears[3], D12, 0.0, 1u);
        s.gears[3].axle = vec2<f32>(0.0);
        s.gears[5] = gear_meshing(s.gears[4], D36, 0.30, 0u);
        s.count = 6u;
    }

    // Mirror the layout: a mirrored gear keeps its teeth, turned to PI - angle.
    if (flip < 0.0) {
        for (var i = 0u; i < s.count; i++) {
            s.gears[i].center.x = -s.gears[i].center.x;
            s.gears[i].angle = PI - s.gears[i].angle;
        }
    }

    // Frame the works: its bounds in modules, scaled to a share of the height.
    var lo = vec2<f32>(1e6);
    var hi = vec2<f32>(-1e6);
    for (var i = 0u; i < s.count; i++) {
        let r = teeth_of(s.gears[i].draw) * 0.5 + select(1.0, 3.5, s.gears[i].draw == DRING);
        lo = min(lo, s.gears[i].center - vec2<f32>(r));
        hi = max(hi, s.gears[i].center + vec2<f32>(r));
    }
    let mid = 0.5 * (lo + hi);
    let size = hi - lo;
    let a = aspect();
    let span = max(size.y, size.x / min(a * 0.55, 2.4));
    let scale = 1.6 / max(span, 1.0);

    // Drift across the canvas on two unequal periods, never resting at an
    // edge, while the works tumble. Every turn pivots on the middle of the
    // works (the sun of a planetary set), so a small circle rides on the drift
    // and that middle never stands still.
    // The view at the near end of the camera's dolly, so a works never leaves it.
    let view_half_w = 1.18 * a;
    let circle = 0.16 * vec2<f32>(cos(t * 0.29), sin(t * 0.29));
    let room = max(view_half_w - 0.5 * size.x * scale - 0.41, 0.0);
    let sweep = 0.62 * sin(t * 0.083 + 1.3) + 0.38 * sin(t * 0.211 + f32(ch) * 2.1);
    let drift = vec3<f32>(room * sweep + circle.x, 0.18 * sin(t * 0.137 + 0.6) + circle.y, 0.0);
    let tumble = mesh_rot_x(0.42 * sin(t * 0.191 + 0.4) + 0.10 * sin(t * 0.47) - 0.18)
        * mesh_rot_y(0.48 * sin(t * 0.143 + f32(ch)) + 0.09 * sin(t * 0.41 + 1.1))
        * mesh_rot_z(0.24 * sin(t * 0.067));
    s.xform = mesh_translate(drift) * tumble * mesh_scale(vec3<f32>(scale))
        * mesh_translate(vec3<f32>(-mid, 0.0));
    return s;
}

fn gear_tone(palette: u32, tone: u32) -> vec3<f32> {
    let i = (palette * 4u + tone) % 12u;
    switch i {
        case 0u: { return vec3<f32>(0.86, 0.20, 0.14); }
        case 1u: { return vec3<f32>(0.16, 0.74, 0.28); }
        case 2u: { return vec3<f32>(0.20, 0.36, 0.96); }
        case 3u: { return vec3<f32>(0.88, 0.62, 0.18); }
        case 4u: { return vec3<f32>(0.16, 0.70, 0.78); }
        case 5u: { return vec3<f32>(0.82, 0.24, 0.66); }
        case 6u: { return vec3<f32>(0.86, 0.70, 0.22); }
        case 7u: { return vec3<f32>(0.50, 0.32, 0.92); }
        case 8u: { return vec3<f32>(0.84, 0.44, 0.24); }
        case 9u: { return vec3<f32>(0.30, 0.50, 0.90); }
        case 10u: { return vec3<f32>(0.26, 0.80, 0.52); }
        default: { return vec3<f32>(0.90, 0.34, 0.46); }
    }
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    let eye = vec3<f32>(0.30 * sin(t * 0.107), 0.20 * cos(t * 0.089), 3.4 + 0.25 * sin(t * 0.093));
    var cam = mesh_camera_persp(eye, vec3<f32>(0.0), 0.76, 0.5, 20.0);
    let env = chapter_env(t);
    // The key light walks round so flat faces never hold one shade, always on
    // the camera's side of the works so they never go black either.
    let a = t * 0.13;
    cam.light_dir = normalize(vec3<f32>(0.75 * cos(a), 0.55 + 0.3 * sin(t * 0.097), 0.95 + 0.30 * sin(a)));
    cam.light_col = vec3<f32>(0.92, 0.92, 0.94) * env;
    cam.fill_col = vec3<f32>(0.22, 0.24, 0.30) * env;
    cam.ambient = vec3<f32>(0.05, 0.05, 0.06) * env;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let s = gear_set(t);
    var seen = 0u;
    for (var i = 0u; i < s.count; i++) {
        let gr = s.gears[i];
        if (draw == DAXLE) {
            if (gr.axle.y <= gr.axle.x) {
                continue;
            }
            if (seen == inst) {
                let r = bore_of(gr.draw) * 0.92;
                let a = vec3<f32>(gr.center, gr.axle.x);
                let b = vec3<f32>(gr.center, gr.axle.y);
                let shaft = mesh_instance_mat(s.xform * mesh_from_to(a, b, r), vec3<f32>(0.46, 0.47, 0.50));
                return mesh_material(shaft, 0.30, 0.60, 0.25 * s.env, vec3<f32>(0.0));
            }
            seen++;
            continue;
        }
        if (gr.draw != draw) {
            continue;
        }
        if (seen == inst) {
            let model = s.xform * mesh_translate(vec3<f32>(gr.center, gr.z)) * mesh_rot_z(gr.angle);
            let col = gear_tone(s.palette + u32(s.kind == 1u), gr.tone);
            let item = mesh_instance_mat(model, col);
            return mesh_material(item, 0.34, 0.45, 0.35 * s.env, vec3<f32>(0.0));
        }
        seen++;
    }
    return mesh_instance_none();
}
