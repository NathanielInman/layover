// The limiter: holds every frame under care.max_average (rule one) on every
// output. See "Hacks" in docs/design.md. `hue.wgsl` is built in front of it.

// As `MAX_OUTPUTS` in renderer.rs.
const MAX_OUTPUTS: u32 = 16u;

struct Limit {
    drive: f32,
    max_average: f32,
    dt: f32,
    hue: f32,
    hue_on: f32,
    outputs: f32,
    canvas: vec2<f32>,
    // Each output's x, y, width and height on the canvas.
    rects: array<vec4<f32>, 16>,
};

@group(0) @binding(0) var hack_tex: texture_2d<f32>;
@group(0) @binding(1) var<uniform> limit: Limit;
// The gain, then the brightest output's average before it.
@group(0) @binding(2) var<storage, read_write> gain: array<f32, 2>;
@group(0) @binding(3) var hack_sampler: sampler;
// Per output: its levels in fixed point, then how many samples they are.
@group(0) @binding(4) var<storage, read_write> sums: array<atomic<u32>, 32>;

// A 16384 x 16384 canvas still adds up inside 32 bits.
const FIXED: f32 = 32.0;

var<workgroup> level: array<f32, 64>;

fn shown(c: vec3<f32>) -> f32 {
    var v = c;
    if (limit.hue_on > 0.5) {
        v = hue_turn(v, limit.hue);
    }
    v = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    return (v.r + v.g + v.b) / 3.0;
}

// Adds up every output's level. One sample sits between four texels, so the
// sampler averages them and no texel goes unmeasured: a sparse grid misses
// thin lines and lets a frame over.
@compute @workgroup_size(8, 8)
fn measure(
    @builtin(local_invocation_index) li: u32,
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) wg: vec3<u32>,
) {
    let texels = textureDimensions(hack_tex);
    let count = (texels + vec2<u32>(1u)) / 2u;
    let size = vec2<f32>(texels);
    level[li] = -1.0;
    if (id.x < count.x && id.y < count.y) {
        let uv = (vec2<f32>(id.xy) * 2.0 + 1.0) / size;
        level[li] = shown(textureSampleLevel(hack_tex, hack_sampler, uv, 0.0).rgb);
    }
    workgroupBarrier();
    if (li < u32(limit.outputs)) {
        let r = limit.rects[li];
        let origin = wg.xy * 8u;
        var sum = 0.0;
        var n = 0u;
        for (var i = 0u; i < 64u; i = i + 1u) {
            let at = origin + vec2<u32>(i % 8u, i / 8u);
            let q = (vec2<f32>(at) * 2.0 + 1.0) / size * limit.canvas - r.xy;
            if (level[i] >= 0.0 && q.x >= 0.0 && q.y >= 0.0 && q.x < r.z && q.y < r.w) {
                sum = sum + level[i];
                n = n + 1u;
            }
        }
        if (n > 0u) {
            atomicAdd(&sums[li * 2u], u32(sum * FIXED + 0.5));
            atomicAdd(&sums[li * 2u + 1u], n);
        }
    }
}

// Sets the gain the brightest output needs. Down at once, so no frame is
// shown over the limit, and back up over a couple of seconds, so a bright
// moment does not pump. The gain only drops in a frame that got brighter by
// as much, and keeps that frame's average where the last one's was.
@compute @workgroup_size(1)
fn ease() {
    var average = 0.0;
    for (var i = 0u; i < MAX_OUTPUTS; i = i + 1u) {
        let sum = f32(atomicExchange(&sums[i * 2u], 0u));
        let n = f32(atomicExchange(&sums[i * 2u + 1u], 0u));
        if (n > 0.0) {
            average = max(average, sum / FIXED / n * limit.drive);
        }
    }
    let needed = min(1.0, limit.max_average / max(average, 0.0001));
    var current = gain[0];
    if (current <= 0.0) {
        current = needed;
    }
    let rise = 1.0 - exp(-limit.dt / 2.0);
    gain[0] = min(needed, current + (needed - current) * rise);
    gain[1] = average;
}
