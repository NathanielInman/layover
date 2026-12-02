// Guard's Lantern: a guard's lantern searches a dark platform, and a picture
// from your folder shows only where its light falls. After Spotlight by
// Rick Schultz.
//
// The reference Tier I hack (`pictures: Some(...)`): it covers the canvas
// with the newest picture, crossfades from the one before it, and keeps the
// light and the picture moving. "Picture hacks" in docs/hacks-catalog.md
// walks through it.

// A lantern's pool of light, in canvas heights.
const POOL: f32 = 0.23;
// The picture's level away from every lantern.
const AMBIENT: f32 = 0.025;

// Picture `k` covering the canvas, a little larger than it needs to be so it
// can drift and breathe without showing an edge: nothing lit sits still.
fn platform(k: i32, p: vec2<f32>, t: f32) -> vec3<f32> {
    let cover = pic_cover(k);
    let h = cover * (1.12 + 0.05 * sin(t * 0.031 + f32(k) * 2.1));
    // How far the center can move before an edge shows, across and up.
    let slack = vec2<f32>(h * pic_aspect(k) - aspect(), h - 1.0) * 0.5;
    let phase = f32(k) * 1.7 + g.seed * TAU;
    let drift = vec2<f32>(sin(t * 0.043 + phase), sin(t * 0.057 + phase * 1.3));
    let center = vec2<f32>(aspect() * 0.5, 0.5) + slack * 0.9 * drift;
    return pic(k, pic_uv(k, p, center, h), h);
}

// 0 to 1 and back on a period of 2, at an even pace, with the turns rounded
// off: a guard walking the length of the platform and back.
fn walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

// Where lantern `i` is at `t`: a steady walk that bounces between the
// platform's ends and edges at speeds that never line up, so it never
// stops and visits the whole platform evenly.
fn lantern(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 37.0 + i * 11.3);
    let margin = 0.12;
    let span = vec2<f32>(aspect() - 2.0 * margin, 1.0 - 2.0 * margin);
    // Canvas heights a second, across and up.
    let speed = vec2<f32>(0.105 + 0.017 * i, 0.071 - 0.009 * i);
    let at = vec2<f32>(walk(t * speed.x / span.x + s * 2.0), walk(t * speed.y / span.y + s * 5.3 + i));
    return vec2<f32>(margin) + span * at;
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    let now = platform(k, p, t);
    let was = platform(k - 1, p, t);
    let picture = mix(was, now, pic_crossfade(t));

    // One lantern per wide screen's worth of canvas.
    let lanterns = clamp(round(aspect() / 1.6), 1.0, 3.0);
    var light = AMBIENT;
    for (var i = 0; i < 3; i = i + 1) {
        let fi = f32(i);
        if (fi >= lanterns) {
            break;
        }
        let d = length(p - lantern(fi, t));
        // A slow, gentle sway of the flame: never a flicker or a strobe.
        let flame = 0.84 + 0.1 * noise(vec2<f32>(t * 0.6, fi * 7.0));
        light = light + flame * exp(-(d * d) / (POOL * POOL));
    }
    let warm = vec3<f32>(1.0, 0.9, 0.74);
    return picture * warm * min(light, 1.0);
}
