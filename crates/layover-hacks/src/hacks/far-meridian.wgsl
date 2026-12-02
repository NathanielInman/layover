// Far Meridian: procedural worlds turning through day and night as they drift across the dark.
// After GLPlanet by David Konerding (xscreensaver), reimplemented from the idea: a lit globe
// turning under a fixed sun with a soft terminator. There are no image files here: continents,
// deserts, ice, banded giants and lava crusts are value noise on the unit sphere, worked out per
// fragment through the Tier M `mesh_surface` hook.
//
// Rule one: each chapter one world crosses the canvas from edge to edge on a slow diagonal, so a
// pixel sits under the disk for at most its diameter over its speed (about 14 s at the slowest),
// the limb never rests, and the sky between worlds is black. The stars stay under the lit level.

const FM_SPEED: f32 = 0.06;
const FM_MARGIN: f32 = 0.12;
const FM_EXTENT_MAX: f32 = 0.66;
const FM_RING_IN: f32 = 1.28;
const FM_RING_OUT: f32 = 2.15;

struct FmWorld {
    center: vec3<f32>,
    radius: f32,
    kind: u32,
    seed: f32,
    // Axis frame (tilt and pitch) and the full frame with the day's spin.
    axis: mat3x3<f32>,
    frame: mat3x3<f32>,
    spin: f32,
    sun: vec3<f32>,
    ringed: bool,
    variant: f32,
};

fn fm_hash(k: f32, i: f32) -> f32 {
    return hash21(vec2<f32>(k * 3.17 + g.seed * 113.0, i * 7.43 + 19.1));
}

fn fm_mat3(m: mat4x4<f32>) -> mat3x3<f32> {
    return mat3x3<f32>(m[0].xyz, m[1].xyz, m[2].xyz);
}

fn fm_period() -> f32 {
    return 2.0 * (aspect() * 0.5 + FM_EXTENT_MAX + FM_MARGIN) / FM_SPEED;
}

fn fm_world(t: f32) -> FmWorld {
    let period = fm_period();
    let k = floor(t / period);
    let s = fract(t / period);
    var w: FmWorld;
    w.seed = fm_hash(k, 0.0) * 100.0;
    // Terran, rust, ice, banded giant, ember: every kind in turn, never the same twice running.
    let kind = (u32(k) * 3u + u32(g.seed * 997.0)) % 5u;
    w.kind = kind;
    w.variant = fm_hash(k, 2.0);
    w.ringed = kind == 3u && fm_hash(k, 3.0) < 0.75;
    let r_max = select(0.42, 0.30, w.ringed);
    w.radius = mix(0.27, r_max, fm_hash(k, 4.0));
    let extent = select(w.radius, w.radius * FM_RING_OUT, w.ringed);

    // A slow diagonal from one side to the other.
    let span = aspect() * 0.5 + extent + FM_MARGIN;
    let dir = select(-1.0, 1.0, fm_hash(k, 5.0) < 0.5);
    let y0 = mix(-0.3, 0.3, fm_hash(k, 6.0));
    let y1 = mix(-0.3, 0.3, fm_hash(k, 7.0));
    let bob = 0.03 * sin(s * TAU * 1.5 + fm_hash(k, 8.0) * TAU);
    w.center = vec3<f32>(dir * mix(-span, span, s), mix(y0, y1, s) + bob, 0.0);

    let tilt = mix(-0.5, 0.5, fm_hash(k, 10.0));
    let pitch = select(mix(0.15, 0.45, fm_hash(k, 11.0)), mix(0.28, 0.5, fm_hash(k, 11.0)), w.ringed);
    let day = mix(34.0, 58.0, fm_hash(k, 12.0));
    let turn = select(1.0, -1.0, fm_hash(k, 13.0) < 0.3);
    w.spin = turn * t * TAU / day + fm_hash(k, 14.0) * TAU;
    w.axis = fm_mat3(mesh_rot_z(tilt) * mesh_rot_x(pitch));
    w.frame = w.axis * fm_mat3(mesh_rot_y(w.spin));

    // The sun sits off to one side, mostly ahead of the viewer, so every world shows a terminator.
    let phi = mix(0.6, 1.6, fm_hash(k, 15.0));
    let side = select(-1.0, 1.0, fm_hash(k, 16.0) < 0.5);
    w.sun = normalize(vec3<f32>(side * sin(phi), mix(-0.35, 0.35, fm_hash(k, 17.0)), cos(phi)));
    return w;
}

// --- Noise on the sphere ----------------------------------------------------

fn fm_hash3(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q = q + dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}

fn fm_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(fm_hash3(i), fm_hash3(i + vec3<f32>(1.0, 0.0, 0.0)), u.x);
    let b = mix(fm_hash3(i + vec3<f32>(0.0, 1.0, 0.0)), fm_hash3(i + vec3<f32>(1.0, 1.0, 0.0)), u.x);
    let c = mix(fm_hash3(i + vec3<f32>(0.0, 0.0, 1.0)), fm_hash3(i + vec3<f32>(1.0, 0.0, 1.0)), u.x);
    let d = mix(fm_hash3(i + vec3<f32>(0.0, 1.0, 1.0)), fm_hash3(i + vec3<f32>(1.0, 1.0, 1.0)), u.x);
    return mix(mix(a, b, u.y), mix(c, d, u.y), u.z);
}

fn fm_fbm(p: vec3<f32>, octaves: i32) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p;
    var norm = 0.0;
    for (var i = 0; i < octaves; i = i + 1) {
        sum = sum + amp * fm_noise(q);
        norm = norm + amp;
        q = q * 2.07 + vec3<f32>(1.7, 9.2, 4.3);
        amp = amp * 0.5;
    }
    return sum / norm;
}

// Rotate a surface direction about the pole (for clouds and storms that outrun the ground).
fn fm_about_pole(d: vec3<f32>, a: f32) -> vec3<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec3<f32>(c * d.x + s * d.z, d.y, -s * d.x + c * d.z);
}

// --- Surfaces ---------------------------------------------------------------

struct FmSurface {
    albedo: vec3<f32>,
    // Night glow (cities, lava), shown only on the dark side.
    glow: vec3<f32>,
    // Ocean gloss for the sun's glint.
    wet: f32,
};

fn fm_terran(d: vec3<f32>, w: FmWorld, t: f32) -> FmSurface {
    var o: FmSurface;
    let o3 = vec3<f32>(w.seed);
    let h = fm_fbm(d * 2.2 + o3, 6) + 0.12 * (fm_fbm(d * 9.0 + o3, 3) - 0.5);
    let sea = 0.5 + 0.06 * (w.variant - 0.5);
    let lat = abs(d.y);
    let land = smoothstep(sea, sea + 0.012, h);
    let deep = vec3<f32>(0.02, 0.07, 0.20);
    let shallow = vec3<f32>(0.04, 0.20, 0.32);
    let water = mix(deep, shallow, smoothstep(sea - 0.08, sea, h));
    let dry = fm_fbm(d * 3.1 + o3 + 7.0, 4);
    let green = mix(vec3<f32>(0.10, 0.26, 0.08), vec3<f32>(0.20, 0.30, 0.10), dry);
    let desert = vec3<f32>(0.50, 0.40, 0.22);
    var ground = mix(green, desert, smoothstep(0.52, 0.66, dry + 0.25 * (1.0 - abs(lat - 0.3) * 3.0)));
    ground = mix(ground, vec3<f32>(0.34, 0.30, 0.26), smoothstep(sea + 0.12, sea + 0.2, h));
    var c = mix(water, ground, land);
    let ice = smoothstep(0.80, 0.86, lat + 0.06 * fm_noise(d * 6.0 + o3));
    c = mix(c, vec3<f32>(0.78, 0.82, 0.86), ice);

    let cd = fm_about_pole(d, t * 0.035);
    let cloud = smoothstep(0.56, 0.74, fm_fbm(cd * 3.4 + o3 + 3.0, 5));
    c = mix(c, vec3<f32>(0.85, 0.86, 0.88), cloud * 0.85);

    let town = smoothstep(0.82, 0.95, fm_noise(d * 60.0 + o3)) * smoothstep(0.5, 0.62, fm_fbm(d * 5.0 + o3 + 11.0, 3));
    o.glow = vec3<f32>(1.0, 0.72, 0.38) * town * land * (1.0 - ice) * (1.0 - cloud) * 0.45;
    o.albedo = c;
    o.wet = (1.0 - land) * (1.0 - ice) * (1.0 - cloud);
    return o;
}

fn fm_rust(d: vec3<f32>, w: FmWorld) -> FmSurface {
    var o: FmSurface;
    let o3 = vec3<f32>(w.seed);
    let h = fm_fbm(d * 2.6 + o3, 6);
    let warp = fm_fbm(d * 5.0 + o3 + 2.0, 3);
    let light = vec3<f32>(0.62, 0.34, 0.18);
    let dark = vec3<f32>(0.24, 0.12, 0.08);
    var c = mix(dark, light, smoothstep(0.35, 0.65, h + 0.15 * (warp - 0.5)));
    // Canyons and craters.
    let canyon = 1.0 - smoothstep(0.0, 0.02, abs(fm_fbm(d * 4.0 + o3 + 5.0, 4) - 0.5));
    c = c * (1.0 - 0.5 * canyon);
    let pit = fm_noise(d * 18.0 + o3);
    c = c * (0.85 + 0.25 * smoothstep(0.55, 0.8, pit));
    let cap = smoothstep(0.88, 0.92, abs(d.y) + 0.05 * fm_noise(d * 8.0 + o3));
    c = mix(c, vec3<f32>(0.80, 0.78, 0.76), cap);
    o.albedo = mix(c, c.zyx * 1.1 + vec3<f32>(0.05, 0.03, 0.0), w.variant * 0.3);
    o.glow = vec3<f32>(0.0);
    o.wet = 0.0;
    return o;
}

fn fm_ice(d: vec3<f32>, w: FmWorld) -> FmSurface {
    var o: FmSurface;
    let o3 = vec3<f32>(w.seed);
    let h = fm_fbm(d * 2.4 + o3, 5);
    let crust = mix(vec3<f32>(0.60, 0.70, 0.76), vec3<f32>(0.82, 0.86, 0.90), smoothstep(0.4, 0.7, h));
    let sea = smoothstep(0.36, 0.33, h);
    var c = mix(crust, vec3<f32>(0.04, 0.10, 0.20), sea);
    // Long fracture lines across the crust.
    let crack = 1.0 - smoothstep(0.0, 0.015, abs(fm_fbm(d * 3.0 + o3 + 9.0, 5) - 0.5));
    c = mix(c, vec3<f32>(0.30, 0.22, 0.20), crack * 0.7 * (1.0 - sea));
    o.albedo = c;
    o.glow = vec3<f32>(0.20, 0.45, 0.55) * crack * 0.05;
    o.wet = sea * 0.6;
    return o;
}

fn fm_giant(d: vec3<f32>, w: FmWorld, t: f32) -> FmSurface {
    var o: FmSurface;
    let o3 = vec3<f32>(w.seed);
    let sd = fm_about_pole(d, t * 0.02);
    let turb = fm_fbm(sd * vec3<f32>(3.0, 9.0, 3.0) + o3, 5);
    let lat = d.y + 0.08 * (turb - 0.5);
    let band = 0.5 + 0.5 * sin(lat * mix(14.0, 22.0, w.variant) + fm_noise(vec3<f32>(lat * 6.0, 0.0, w.seed)) * 3.0);
    let fine = fm_fbm(vec3<f32>(lat * 40.0, sd.x * 2.0, sd.z * 2.0) + o3, 3);
    let warm = w.variant < 0.6;
    let a = select(vec3<f32>(0.20, 0.34, 0.42), vec3<f32>(0.62, 0.50, 0.34), warm);
    let b = select(vec3<f32>(0.52, 0.66, 0.70), vec3<f32>(0.80, 0.72, 0.58), warm);
    var c = mix(a, b, band) * (0.85 + 0.3 * fine);
    // One great storm riding a southern band.
    let storm_at = normalize(vec3<f32>(cos(w.seed), -0.38, sin(w.seed)));
    let sd2 = fm_about_pole(d, -t * 0.03);
    let q = sd2 - storm_at;
    let oval = length(vec2<f32>(dot(q, normalize(vec3<f32>(-storm_at.z, 0.0, storm_at.x))) * 0.6, q.y));
    let storm = 1.0 - smoothstep(0.06, 0.11, oval);
    c = mix(c, select(vec3<f32>(0.75, 0.82, 0.86), vec3<f32>(0.72, 0.36, 0.22), warm), storm * 0.8);
    o.albedo = c;
    o.glow = vec3<f32>(0.0);
    o.wet = 0.0;
    return o;
}

fn fm_ember(d: vec3<f32>, w: FmWorld, t: f32) -> FmSurface {
    var o: FmSurface;
    let o3 = vec3<f32>(w.seed);
    let h = fm_fbm(d * 2.8 + o3, 5);
    let crust = mix(vec3<f32>(0.08, 0.07, 0.07), vec3<f32>(0.22, 0.19, 0.18), smoothstep(0.4, 0.7, h));
    let vein = 1.0 - smoothstep(0.0, 0.03, abs(fm_fbm(d * 3.5 + o3 + 4.0, 5) - 0.5));
    let pool = smoothstep(0.30, 0.25, h);
    let heat = max(vein, pool) * (0.75 + 0.25 * sin(t * 0.7 + h * 20.0));
    o.albedo = mix(crust, vec3<f32>(0.30, 0.10, 0.04), max(vein, pool));
    o.glow = mix(vec3<f32>(0.9, 0.30, 0.06), vec3<f32>(1.0, 0.62, 0.20), pool) * heat * 0.5;
    o.wet = 0.0;
    return o;
}

fn fm_surface(d: vec3<f32>, w: FmWorld, t: f32) -> FmSurface {
    switch w.kind {
        case 1u: {
            return fm_rust(d, w);
        }
        case 2u: {
            return fm_ice(d, w);
        }
        case 3u: {
            return fm_giant(d, w, t);
        }
        case 4u: {
            return fm_ember(d, w, t);
        }
        default: {
            return fm_terran(d, w, t);
        }
    }
}

fn fm_air(w: FmWorld) -> vec3<f32> {
    switch w.kind {
        case 1u: {
            return vec3<f32>(0.9, 0.55, 0.40);
        }
        case 2u: {
            return vec3<f32>(0.55, 0.75, 1.0);
        }
        case 3u: {
            return select(vec3<f32>(0.45, 0.70, 0.85), vec3<f32>(0.85, 0.75, 0.55), w.variant < 0.6);
        }
        case 4u: {
            return vec3<f32>(0.9, 0.45, 0.25);
        }
        default: {
            return vec3<f32>(0.35, 0.55, 1.0);
        }
    }
}

// Ring density at `r` planet radii (0 in the gaps).
fn fm_ring_density(r: f32, w: FmWorld) -> f32 {
    let x = (r - FM_RING_IN) / (FM_RING_OUT - FM_RING_IN);
    let bands = 0.55 + 0.45 * fm_noise(vec3<f32>(r * 26.0, w.seed, 0.0));
    let gap = smoothstep(0.012, 0.03, abs(x - mix(0.55, 0.7, w.variant)));
    let edges = smoothstep(0.0, 0.04, x) * smoothstep(1.0, 0.92, x);
    return bands * gap * edges;
}

// --- Tier M hooks -------------------------------------------------------------

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_ortho(vec3<f32>(0.0, 0.0, 4.0), vec3<f32>(0.0), 0.5, 0.5, 8.0);
    cam.light_dir = fm_world(t).sun;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let w = fm_world(t);
    let at = mesh_translate(w.center);
    if (draw == 0u) {
        let r = w.radius * 2.0;
        let m = at * mat4x4<f32>(
            vec4<f32>(w.frame[0] * r, 0.0),
            vec4<f32>(w.frame[1] * r, 0.0),
            vec4<f32>(w.frame[2] * r, 0.0),
            vec4<f32>(0.0, 0.0, 0.0, 1.0),
        );
        return mesh_instance_mat(m, vec3<f32>(1.0));
    }
    if (!w.ringed) {
        return mesh_instance_none();
    }
    // The torus primitive lies in its XY plane and spans 0.2 to 0.5; lay it flat in the equator
    // plane (its Z on the pole), a little wider than the rings so the fragment cut, not the
    // facets, draws their edges. The minus keeps the frame right-handed for back-face culling.
    let s = w.radius * FM_RING_OUT * 2.1;
    let m = at * mat4x4<f32>(
        vec4<f32>(w.axis[0] * s, 0.0),
        vec4<f32>(-w.axis[2] * s, 0.0),
        vec4<f32>(w.axis[1] * 0.004, 0.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
    return mesh_instance_mat(m, vec3<f32>(1.0));
}

fn fm_shade_ring(in: MeshVsOut, w: FmWorld) -> vec4<f32> {
    let q = transpose(w.axis) * (in.world_pos - w.center);
    let r = length(q.xz) / w.radius;
    if (r < FM_RING_IN || r > FM_RING_OUT) {
        discard;
    }
    let dens = fm_ring_density(r, w);
    if (dens < 0.08) {
        discard;
    }
    // The planet's shadow across the rings.
    let to_c = w.center - in.world_pos;
    let along = dot(to_c, w.sun);
    let miss = length(to_c - w.sun * along);
    let shade = select(1.0, smoothstep(w.radius * 0.97, w.radius * 1.03, miss), along > 0.0);
    let face = abs(dot(w.axis[1], w.sun));
    let tint = mix(vec3<f32>(0.58, 0.52, 0.42), vec3<f32>(0.70, 0.66, 0.58), fm_noise(vec3<f32>(r * 9.0, w.seed, 1.0)));
    let lit = tint * dens * (0.12 + 0.75 * (0.35 + 0.65 * face) * shade);
    return vec4<f32>(lit, 1.0);
}

fn mesh_surface(in: MeshVsOut, cam: MeshCamera, front_facing: bool) -> vec4<f32> {
    let t = g.time;
    let w = fm_world(t);
    if (mesh_draw_index() == 1u) {
        return fm_shade_ring(in, w);
    }
    let n = normalize(in.world_pos - w.center);
    let d = transpose(w.frame) * n;
    let v = vec3<f32>(0.0, 0.0, 1.0);
    let l = w.sun;
    let sf = fm_surface(d, w, t);

    let ndl = dot(n, l);
    let lambert = max(ndl, 0.0);
    let day = smoothstep(-0.06, 0.14, ndl);
    let dusk = smoothstep(-0.05, 0.05, ndl) * (1.0 - smoothstep(0.05, 0.3, ndl));

    var shadow = 1.0;
    if (w.ringed) {
        // The rings' shadow on the globe.
        let up = w.axis[1];
        let denom = dot(l, up);
        if (abs(denom) > 1e-3) {
            let s = dot(w.center - in.world_pos, up) / denom;
            let hit = in.world_pos + l * s;
            let r = length(hit - w.center) / w.radius;
            if (s > 0.0 && r > FM_RING_IN && r < FM_RING_OUT) {
                shadow = 1.0 - 0.6 * fm_ring_density(r, w);
            }
        }
    }

    let sun_col = mix(vec3<f32>(1.0, 0.97, 0.92), vec3<f32>(1.0, 0.62, 0.38), dusk);
    var c = sf.albedo * (0.035 + 0.95 * pow(lambert, 0.85) * shadow) * sun_col;
    let h = normalize(l + v);
    c = c + vec3<f32>(0.9, 0.85, 0.75) * pow(max(dot(n, h), 0.0), 70.0) * 0.45 * sf.wet * day * shadow;
    c = c + sf.glow * (1.0 - day);

    // Thin air on the limb, brightest toward the sun.
    let rim = fresnel(n, v, 3.0);
    c = c + fm_air(w) * rim * 0.45 * smoothstep(-0.25, 0.35, ndl);
    return vec4<f32>(c, 1.0);
}

// --- Background: dim stars and the atmosphere's halo -------------------------

fn fm_stars(p: vec2<f32>, t: f32) -> f32 {
    var sum = 0.0;
    for (var layer = 0; layer < 2; layer = layer + 1) {
        let scale = select(26.0, 55.0, layer == 1);
        let q = p * scale;
        let cell = floor(q);
        let h = hash22(cell + f32(layer) * 37.0 + g.seed * 17.0);
        let on = step(0.86, hash21(cell * 1.31 + 5.0 + f32(layer)));
        let dd = length(q - cell - 0.2 - 0.6 * h);
        let tw = 0.6 + 0.4 * sin(t * (0.4 + h.x) + h.y * TAU);
        sum = sum + on * (1.0 - smoothstep(0.0, 0.07, dd)) * (0.35 + 0.65 * h.x) * tw;
    }
    return sum;
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let w = fm_world(t);
    var c = vec3<f32>(0.7, 0.75, 0.85) * min(fm_stars(p, t), 1.0) * 0.16;

    let at = vec2<f32>(w.center.x + aspect() * 0.5, w.center.y + 0.5);
    let q = p - at;
    let dist = length(q) - w.radius;
    if (dist > 0.0) {
        // Hide the stars behind the disk's halo and glow on the sunlit side.
        let toward = dot(q / max(length(q), 1e-4), normalize(w.sun.xy + vec2<f32>(1e-4, 0.0)));
        let lit = smoothstep(-0.6, 0.6, toward * length(w.sun.xy) + w.sun.z * 0.3);
        let glow = exp(-dist / (0.022 * w.radius / 0.35)) * 0.32 * lit;
        c = c * smoothstep(0.0, 0.01, dist) + fm_air(w) * glow;
    }
    return c;
}
