// Hive Wire: glowing wires crawl cell to cell across a tilted honeycomb,
// branching outward from a few sparks, and fade behind their own front so no
// cell holds lit. Each round lights new sparks somewhere else on the comb.
// Tier M: draw 0 is one square bar per neighbor pair, draw 1 one hex stud per
// cell, both laid on a slowly turning plane.
// After xscreensaver's Hextrail by Jamie Zawinski.
//
// The growth is stateless. In round `e` a cell's arrival time is its distance
// from the spark that reaches it first, at `HW_PACE` seconds per cell, plus a
// small per-cell lag. Every cell has a neighbor at least 0.73 cells closer to
// that spark, so with `HW_PACE * 0.73 - HW_LAG >= HW_GAP` some neighbor always
// lit at least `HW_GAP` seconds earlier. A cell's parent is one of those
// earlier neighbors, picked by hash, which turns the front into a random
// branching tree. The wires are the parent links, plus a few cross links.

const HW_N: i32 = 24;
const HW_SIDE: u32 = 49u;
const HW_RADIUS: f32 = 20.5;
const HW_SQRT3_2: f32 = 0.8660254;

const HW_ROUND: f32 = 20.0;
const HW_KEEP: i32 = 3;
const HW_SPARKS: i32 = 2;
const HW_PACE: f32 = 1.1;
const HW_LAG: f32 = 0.35;
const HW_GAP: f32 = 0.4;
const HW_LIFE: f32 = 12.0;
const HW_CROSS: f32 = 0.1;

const HW_BAR_W: f32 = 0.085;
const HW_BAR_H: f32 = 0.05;
const HW_STUD_R: f32 = 0.16;
const HW_STUD_H: f32 = 0.07;

fn hw_dir(i: i32) -> vec2<i32> {
    switch (i) {
        case 0: { return vec2<i32>(1, 0); }
        case 1: { return vec2<i32>(0, 1); }
        case 2: { return vec2<i32>(-1, 1); }
        case 3: { return vec2<i32>(-1, 0); }
        case 4: { return vec2<i32>(0, -1); }
        default: { return vec2<i32>(1, -1); }
    }
}

fn hw_world(c: vec2<i32>) -> vec2<f32> {
    return vec2<f32>(f32(c.x) + 0.5 * f32(c.y), HW_SQRT3_2 * f32(c.y));
}

fn hw_in_field(c: vec2<i32>) -> bool {
    return length(hw_world(c)) <= HW_RADIUS;
}

fn hw_slot(slot: u32) -> vec2<i32> {
    return vec2<i32>(i32(slot % HW_SIDE) - HW_N, i32(slot / HW_SIDE) - HW_N);
}

fn hw_key(e: f32) -> f32 {
    return e * 7.31 + g.seed * 113.0;
}

fn hw_cell_hash(c: vec2<i32>, e: f32, salt: f32) -> f32 {
    return hash21(vec2<f32>(c) * vec2<f32>(1.37, 0.91) + vec2<f32>(hw_key(e) + salt, salt * 3.1));
}

// The sparks of a round: a disc around the turning point so they land in
// view, one at the start and one a few seconds later. A new round starts
// every `HW_ROUND` while the last `HW_KEEP` still grow and fade, so
// something is always growing.
struct HwSparks {
    at: array<vec2<f32>, 2>,
    start: array<f32, 2>,
};

fn hw_sparks(e: f32) -> HwSparks {
    var s: HwSparks;
    for (var k = 0; k < HW_SPARKS; k = k + 1) {
        let h = hash22(vec2<f32>(hw_key(e), f32(k) * 17.3 + 4.1));
        let r = 11.0 * sqrt(h.x);
        let a = TAU * h.y;
        let y = round(r * sin(a) / HW_SQRT3_2);
        let x = round(r * cos(a) - 0.5 * y);
        s.at[k] = hw_world(vec2<i32>(i32(x), i32(y)));
        let jitter = 3.0 * hash11(hw_key(e) * 3.7 + f32(k) * 5.3);
        s.start[k] = select(5.0 + jitter, 0.0, k == 0);
    }
    return s;
}

// The first spark to reach `c`: its index, distance and arrival time.
struct HwReach {
    k: i32,
    dist: f32,
    at: f32,
};

fn hw_reach(c: vec2<i32>, s: HwSparks, e: f32) -> HwReach {
    var sp = s;
    let p = hw_world(c);
    var best = HwReach(0, 0.0, 1e9);
    for (var k = 0; k < HW_SPARKS; k = k + 1) {
        let d = length(p - sp.at[k]);
        let b = sp.start[k] + HW_PACE * d;
        if (b < best.at) {
            best = HwReach(k, d, b);
        }
    }
    best.at = best.at + HW_LAG * hw_cell_hash(c, e, 0.0);
    return best;
}

// One of the neighbors that lit at least `HW_GAP` before `c`, picked by hash;
// `c` itself for a spark.
fn hw_parent(c: vec2<i32>, r: HwReach, s: HwSparks, e: f32) -> vec2<i32> {
    if (r.dist < 0.01) {
        return c;
    }
    var pick = c;
    var seen = 0.0;
    for (var i = 0; i < 6; i = i + 1) {
        let n = c + hw_dir(i);
        if (hw_reach(n, s, e).at <= r.at - HW_GAP) {
            seen = seen + 1.0;
            if (hw_cell_hash(c, e, 5.0 + f32(i)) * seen < 1.0) {
                pick = n;
            }
        }
    }
    return pick;
}

fn hw_color(e: f32, k: i32, dist: f32) -> vec3<f32> {
    let h = hash11(hw_key(e) * 1.9 + 0.7) + f32(k) * 0.29 + dist * 0.025;
    return 0.5 + 0.5 * cos(TAU * (h + vec3<f32>(0.0, 0.333, 0.667)));
}

// How lit a wire or stud is `u` seconds after it finished lighting, in a
// round `age` seconds old. `HW_KEEP` rounds are drawn at once, so anything
// still lit when its round is about to drop out fades away first.
fn hw_fade(u: f32, age: f32) -> f32 {
    let x = clamp(1.0 - u / HW_LIFE, 0.0, 1.0);
    let keep = f32(HW_KEEP) * HW_ROUND;
    let late = 1.0 - smoothstep(keep - 8.0, keep, age);
    return x * sqrt(x) * late;
}

// One wire in round `e`: from, to, start, end, color.
struct HwWire {
    on: bool,
    a: vec2<i32>,
    b: vec2<i32>,
    t0: f32,
    t1: f32,
    col: vec3<f32>,
};

fn hw_wire(c: vec2<i32>, n: vec2<i32>, e: f32, s: HwSparks, rc: HwReach) -> HwWire {
    let rn = hw_reach(n, s, e);
    if (all(hw_parent(c, rc, s, e) == n)) {
        return HwWire(true, n, c, rn.at, rc.at, hw_color(e, rc.k, rc.dist));
    }
    if (all(hw_parent(n, rn, s, e) == c)) {
        return HwWire(true, c, n, rc.at, rn.at, hw_color(e, rn.k, rn.dist));
    }
    if (hw_cell_hash(c + n, e, 9.0 + f32(c.x - n.x) * 2.0 + f32(c.y - n.y)) < HW_CROSS) {
        if (rc.at < rn.at) {
            return HwWire(true, c, n, rc.at, max(rn.at, rc.at + HW_PACE), hw_color(e, rn.k, rn.dist));
        }
        return HwWire(true, n, c, rn.at, max(rc.at, rn.at + HW_PACE), hw_color(e, rc.k, rc.dist));
    }
    return HwWire(false, c, n, 0.0, 0.0, vec3<f32>(0.0));
}

// A flat square bar from `a` to `b`, top face up.
fn hw_bar(a: vec3<f32>, b: vec3<f32>) -> mat4x4<f32> {
    let d = b - a;
    let len = length(d);
    if (len < 1e-4) {
        return mesh_scale(vec3<f32>(0.0));
    }
    let y = d / len;
    let z = vec3<f32>(0.0, 1.0, 0.0);
    let x = normalize(cross(y, z));
    let mid = 0.5 * (a + b);
    return mat4x4<f32>(
        vec4<f32>(x * HW_BAR_W, 0.0),
        vec4<f32>(y * len, 0.0),
        vec4<f32>(z * HW_BAR_H, 0.0),
        vec4<f32>(mid, 1.0),
    );
}

fn hw_glow(model: mat4x4<f32>, col: vec3<f32>, level: f32) -> MeshInstance {
    return mesh_material(mesh_instance_mat(model, col * 0.25 * level), 0.45, 0.2, 0.35 * level, col * level);
}

// Whether cell `c` is near enough the view to draw. The instance hook runs
// for every vertex, so cells off screen skip the growth search.
fn hw_on_screen(c: vec2<i32>, cam: MeshCamera) -> bool {
    let p = hw_world(c);
    let clip = cam.proj * (cam.view * vec4<f32>(p.x, 0.0, p.y, 1.0));
    if (clip.w <= 0.0) {
        return false;
    }
    return all(abs(clip.xy) <= vec2<f32>(1.35 * clip.w + 0.8));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    let yaw = t * 0.021 + g.seed * TAU;
    let pitch = 0.98 + 0.08 * sin(t * 0.013 + 1.3);
    let look = vec3<f32>(1.4 * sin(t * 0.017), 0.0, 1.1 * cos(t * 0.011));
    let eye = look + 12.5 * vec3<f32>(sin(yaw) * cos(pitch), sin(pitch), cos(yaw) * cos(pitch));
    var cam = mesh_camera_persp(eye, look, 0.66, 0.5, 80.0);
    cam.light_dir = normalize(vec3<f32>(0.3, 1.0, 0.25));
    cam.light_col = vec3<f32>(0.55);
    cam.fill_col = vec3<f32>(0.12);
    cam.ambient = vec3<f32>(0.02);
    cam.fog_density = 0.0021;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let round_now = floor(t / HW_ROUND);
    let cam = mesh_camera(t);
    if (draw == 0u) {
        let c = hw_slot(inst / 3u);
        let n = c + hw_dir(i32(inst % 3u));
        if (!hw_in_field(c) || !hw_in_field(n) || !hw_on_screen(c, cam)) {
            return mesh_instance_none();
        }
        // The live rounds; the brightest wire wins, so one growing now
        // wins over an old one fading out.
        var best_level = 0.0;
        var best = mesh_instance_none();
        for (var back = 0; back < HW_KEEP; back = back + 1) {
            let e = round_now - f32(back);
            let age = t - e * HW_ROUND;
            // A wire lights within a cell's pace of `c` and is dark a life
            // later: outside that, skip the parent search.
            let s = hw_sparks(e);
            let rc = hw_reach(c, s, e);
            if (age < rc.at - HW_PACE - HW_LAG || age > rc.at + 2.0 * HW_PACE + HW_LAG + HW_LIFE) {
                continue;
            }
            let w = hw_wire(c, n, e, s, rc);
            if (!w.on || age <= w.t0) {
                continue;
            }
            let grow = clamp((age - w.t0) / max(w.t1 - w.t0, 1e-3), 0.0, 1.0);
            let level = select(hw_fade(age - w.t1, age), hw_fade(0.0, age), age < w.t1);
            if (level <= best_level) {
                continue;
            }
            best_level = level;
            let pa = hw_world(w.a);
            let pb = mix(pa, hw_world(w.b), grow);
            let model = hw_bar(
                vec3<f32>(pa.x, HW_BAR_H * 0.5, pa.y),
                vec3<f32>(pb.x, HW_BAR_H * 0.5, pb.y),
            );
            best = hw_glow(model, w.col, 0.9 * level);
        }
        return best;
    }

    let c = hw_slot(inst);
    if (!hw_in_field(c) || !hw_on_screen(c, cam)) {
        return mesh_instance_none();
    }
    var best_level = 0.0;
    var best = mesh_instance_none();
    for (var back = 0; back < HW_KEEP; back = back + 1) {
        let e = round_now - f32(back);
        let age = t - e * HW_ROUND;
        let r = hw_reach(c, hw_sparks(e), e);
        let u = age - r.at;
        if (u <= 0.0) {
            continue;
        }
        let flash = exp(-u * 2.5);
        let level = hw_fade(u, age) * (0.8 + 0.2 * flash);
        if (level <= best_level) {
            continue;
        }
        best_level = level;
        let p = hw_world(c);
        let size = HW_STUD_R * 2.0 * (1.0 + 0.45 * flash);
        let model = mesh_trs(
            vec3<f32>(p.x, HW_STUD_H * 0.5, p.y),
            vec3<f32>(0.0, PI / 6.0, 0.0),
            vec3<f32>(size, HW_STUD_H, size),
        );
        let col = mix(hw_color(e, r.k, r.dist), vec3<f32>(1.0), 0.35 * flash);
        best = hw_glow(model, col, level);
    }
    return best;
}
