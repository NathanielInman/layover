// Tier I pictures (`pictures: Some(...)`): pictures from the folder
// `[saver] images` names, never the desktop. The renderer decodes each one
// upright, stretches it to a square layer of a texture array with mipmaps,
// and keeps its real aspect here, so every helper below thinks in the
// picture's own shape.
//
// Pictures arrive one at a time. Picture `k` (0, 1, 2, ... counted from the
// start of this hack's turn) sits in slot `k % pics.slots` until picture
// `k + slots` replaces it. `pic_newest()` is the latest to arrive, so the
// ones on the GPU are `pic_newest() - slots + 1` up to `pic_newest()`.
// Until the first arrives (a folder can take a moment) `pic_newest()` is -1
// and `pic()` returns black.
//
// Picture coordinates (`uv`) run 0..1 across and 0..1 up, like `p`: (0, 0)
// is the picture's bottom left whatever its shape.
//
// The usual shape of a hack:
//
//     let k = pic_newest();
//     let h = pic_cover(k);                       // or pic_contain(k), or any size
//     let c = vec2<f32>(aspect() * 0.5, 0.5);     // where its center sits
//     let now = pic(k, pic_uv(k, p, c, h), h);
//     let was = pic(k - 1, pic_uv(k - 1, p, c, pic_cover(k - 1)), pic_cover(k - 1));
//     let col = mix(was, now, pic_crossfade(t));
//
// Rule one still applies: a picture is a still image, so keep it moving
// (drift, zoom, a moving light) and keep most of the frame dark.

struct Pictures {
    // Latest picture to arrive, -1 before the first.
    newest: f32,
    // Seconds each picture leads (`Pictures::hold_secs`).
    hold: f32,
    // Crossfade seconds (`Pictures::fade_secs`).
    fade: f32,
    // Slots on the GPU (`Pictures::slots`).
    slots: f32,
    // Texels along each side of a layer.
    edge: f32,
    // How many different pictures the folder has (0 while it is searched).
    count: f32,
    _pad0: f32,
    _pad1: f32,
    // Per slot: aspect (width / height), arrival time `t`, picture number, unused.
    slot: array<vec4<f32>, 16>,
};

@group(PIC_GROUP) @binding(0) var pic_tex: texture_2d_array<f32>;
@group(PIC_GROUP) @binding(1) var pic_smp: sampler;
@group(PIC_GROUP) @binding(2) var<uniform> pics: Pictures;

// The latest picture to arrive, -1 before the first.
fn pic_newest() -> i32 {
    return i32(pics.newest);
}

// Whether picture `k` has arrived and is still on the GPU.
fn pic_has(k: i32) -> bool {
    let n = pic_newest();
    return k >= 0 && k <= n && k > n - i32(pics.slots);
}

fn pic_slot(k: i32) -> u32 {
    return u32(max(k, 0)) % u32(max(pics.slots, 1.0));
}

// Picture `k`'s width over its height (1 when it isn't here).
fn pic_aspect(k: i32) -> f32 {
    if (!pic_has(k)) {
        return 1.0;
    }
    return pics.slot[pic_slot(k)].x;
}

// Seconds since picture `k` arrived at hack time `t`; -1 when it isn't here.
fn pic_age(k: i32, t: f32) -> f32 {
    if (!pic_has(k)) {
        return -1.0;
    }
    return max(t - pics.slot[pic_slot(k)].y, 0.0);
}

// 0 to 1 (eased) over `fade_secs` after the newest picture arrived: mix from
// picture `pic_newest() - 1` to `pic_newest()` with it. 1 when there is no
// earlier picture to fade from.
fn pic_crossfade(t: f32) -> f32 {
    let k = pic_newest();
    if (k < 0) {
        return 0.0;
    }
    if (!pic_has(k - 1) || pics.fade <= 0.0) {
        return 1.0;
    }
    return smoothstep(0.0, 1.0, pic_age(k, t) / pics.fade);
}

// The height, in canvas heights, at which picture `k` fits whole inside the
// canvas (letterboxed).
fn pic_contain(k: i32) -> f32 {
    return min(1.0, aspect() / pic_aspect(k));
}

// The height at which picture `k` covers the whole canvas (cropped).
fn pic_cover(k: i32) -> f32 {
    return max(1.0, aspect() / pic_aspect(k));
}

// Picture coordinates of canvas point `p` for picture `k` drawn `height`
// canvas heights tall (its width follows its aspect), centered on `center`.
// Rotate or warp `p` first for anything fancier.
fn pic_uv(k: i32, p: vec2<f32>, center: vec2<f32>, height: f32) -> vec2<f32> {
    let q = (p - center) / max(height, 1e-4);
    return vec2<f32>(q.x / pic_aspect(k) + 0.5, q.y + 0.5);
}

// Picture `k` at `uv`, filtered, for a picture shown `height` canvas heights
// tall: that picks the mip level, so a small picture doesn't shimmer, and
// antialiases its border. Black outside 0..1 and when `k` isn't here.
// Safe anywhere (it never takes derivatives), vertex shaders included.
fn pic(k: i32, uv: vec2<f32>, height: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let a = pic_aspect(k);
    // One output pixel, in picture heights, and in picture widths.
    let px = 1.0 / max(height * g.target_size.y, 1.0);
    let texels = pics.edge * px * max(1.0, 1.0 / a);
    let lod = log2(max(texels, 1.0));
    let c = textureSampleLevel(pic_tex, pic_smp, vec2<f32>(uv.x, 1.0 - uv.y), pic_slot(k), lod).rgb;
    let edge_u = clamp(min(uv.x, 1.0 - uv.x) * a / px + 0.5, 0.0, 1.0);
    let edge_v = clamp(min(uv.y, 1.0 - uv.y) / px + 0.5, 0.0, 1.0);
    return c * edge_u * edge_v;
}

// A soft frame: 1 inside the picture, falling to 0 over `soft` (in picture
// heights) at its edges. Multiply by it to vignette a picture.
fn pic_inside(k: i32, uv: vec2<f32>, soft: f32) -> f32 {
    let a = pic_aspect(k);
    let d = min(min(uv.x, 1.0 - uv.x) * a, min(uv.y, 1.0 - uv.y));
    return smoothstep(0.0, max(soft, 1e-4), d);
}
