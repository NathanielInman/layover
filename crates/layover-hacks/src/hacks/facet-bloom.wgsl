// Facet Bloom: the uniform polyhedra tumbling across the dark, each growing
// out of the one before it. A truncated cube buds through a cube's faces, a
// cuboctahedron through that, and so on through the Platonic, Archimedean
// and snub solids of each symmetry family into the four Kepler-Poinsot stars
// and round again.
//
// Tier M: polyhedra.rs builds every solid by Wythoff's kaleidoscope as one
// mesh per face class (the 3, 4 or 5-fold axis, the 3-fold axis, the 2-fold
// axis, a snub's twisted triangles). Faces take their color from their class,
// so a cube's squares and the octagons that replace them share a color. The
// newcomer starts hidden inside the last solid and grows until both stand
// full size as a compound, then the last one sinks inside it; the depth
// buffer does the rest.
//
// After xscreensaver's Polyhedra (Dr. Zvi Har'El and Jamie Zawinski).

const SOLID_COUNT: u32 = 22u;
const DRAW_COUNT: u32 = 41u;
// Seconds each solid holds the stage, and how long a change takes.
const SLOT_SECS: f32 = 27.0;
const MORPH_SECS: f32 = 6.0;
// A solid scaled to this share of the other's inner radius is hidden in it.
const HIDE: f32 = 0.96;
const EYE_Z: f32 = 7.0;
const FOV_Y: f32 = 0.56;

// Each draw as solid * 4 + class, in polyhedra::DRAWS order.
fn draw_entry(draw: u32) -> u32 {
    let DRAW_TABLE = array<u32, 41>(0u, 4u, 5u, 8u, 12u, 13u, 16u, 17u, 20u, 21u, 25u, 28u, 29u, 30u, 32u, 33u, 34u, 36u, 37u, 39u, 40u, 44u, 45u, 48u, 49u, 52u, 53u, 57u, 60u, 61u, 62u, 64u, 65u, 66u, 68u, 69u, 71u, 72u, 76u, 80u, 85u);
    return DRAW_TABLE[min(draw, DRAW_COUNT - 1u)];
}

// The nearest drawn point of each solid at circumradius 1
// (polyhedra::inner_radii).
fn solid_inner(solid: u32) -> f32 {
    let INNER_TABLE = array<f32, 22>(0.3333, 0.5222, 0.5774, 0.6786, 0.7071, 0.7746, 0.5774, 0.8629, 0.8259, 0.8503, 0.7947, 0.8385, 0.8507, 0.9150, 0.7947, 0.9246, 0.9049, 0.9189, 0.4472, 0.4472, 0.1876, 0.1876);
    return INNER_TABLE[min(solid, SOLID_COUNT - 1u)];
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(_t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, EYE_Z), vec3<f32>(0.0), FOV_Y, 1.0, 20.0);
    cam.fill_col = vec3<f32>(0.30, 0.32, 0.38);
    cam.ambient = vec3<f32>(0.09, 0.09, 0.10);
    return cam;
}

struct Turn {
    cur: u32,
    prev: u32,
    // How far the newcomer has grown and the last solid has sunk, 0 to 1.
    grown: f32,
    sunk: f32,
};

// A change buds the newcomer through the last solid's faces until both stand
// full size as a compound, then sinks the last one inside it.
fn turn(t: f32) -> Turn {
    let start = u32(floor(fract(g.seed * 7.13) * f32(SOLID_COUNT)));
    let k = floor(max(t, 0.0) / SLOT_SECS);
    let u = (max(t, 0.0) - k * SLOT_SECS) / MORPH_SECS;
    let cur = (u32(k) + start) % SOLID_COUNT;
    let prev = (cur + SOLID_COUNT - 1u) % SOLID_COUNT;
    return Turn(cur, prev, smoothstep(0.0, 0.6, u), smoothstep(0.4, 1.0, u));
}

fn half_view() -> vec2<f32> {
    let half_h = EYE_Z * tan(FOV_Y * 0.5);
    return vec2<f32>(half_h * aspect(), half_h);
}

// A solid's radius. Smaller on a canvas too narrow to wander across: full
// size it would fill the width and light the same middle all along.
fn solid_size() -> f32 {
    return min(1.0, half_view().x / 2.6);
}

// The solid's path: a slow figure across whatever room the canvas leaves.
fn wander(t: f32) -> vec3<f32> {
    let half = half_view();
    let size = solid_size();
    let room = vec2<f32>(max(half.x - 1.2 * size, 0.0), max(half.y - 1.15 * size, 0.0));
    let ph = g.seed * TAU;
    return vec3<f32>(
        room.x * sin(t * 0.031 + ph),
        room.y * sin(t * 0.047 + ph * 1.7 + 1.1),
        0.25 * sin(t * 0.023 + ph * 0.6),
    );
}

fn tumble(t: f32) -> mat4x4<f32> {
    let wobble = 0.5 * sin(t * 0.041);
    return mesh_rot_z(t * 0.13 + wobble) * mesh_rot_y(t * 0.37) * mesh_rot_x(t * 0.23 - wobble);
}

// Four RGB-balanced face colors, one per class.
fn class_color(fclass: u32) -> vec3<f32> {
    switch fclass {
        case 0u: { return vec3<f32>(0.95, 0.56, 0.24); }
        case 1u: { return vec3<f32>(0.24, 0.66, 0.95); }
        case 2u: { return vec3<f32>(0.52, 0.90, 0.40); }
        default: { return vec3<f32>(0.86, 0.38, 0.84); }
    }
}

fn mesh_instance(draw: u32, _inst: u32, t: f32) -> MeshInstance {
    let entry = draw_entry(draw);
    let solid = entry / 4u;
    let fclass = entry % 4u;
    let tr = turn(t);
    var scale = 0.0;
    if (solid == tr.cur) {
        scale = mix(solid_inner(tr.prev) * HIDE, 1.0, tr.grown);
    } else if (solid == tr.prev && tr.sunk < 1.0) {
        scale = mix(1.0, solid_inner(tr.cur) * HIDE, tr.sunk);
    }
    if (scale <= 0.0) {
        return mesh_instance_none();
    }
    let model = mesh_translate(wander(t)) * tumble(t) * mesh_scale(vec3<f32>(scale * solid_size()));
    let col = class_color(fclass);
    return mesh_material(mesh_instance_mat(model, col), 0.42, 0.10, 0.30, col * 0.03);
}
