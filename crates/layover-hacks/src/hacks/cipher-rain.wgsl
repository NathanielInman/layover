// Cipher Rain: strands of Layover's own signal marks raining down columns at
// five depths while the camera drifts slowly forward between them and sways
// side to side. Each strand has a bright head and a fading trail, and its
// marks keep changing as it falls. After GLMatrix and XMatrix by Jamie
// Zawinski; the marks are an original script, not any real alphabet.
//
// Rule one: every strand falls, the marks under it change, each depth
// slides past the camera and fades out before it reaches it, and the hack
// hands off after care.text_rotate.

const LAYERS: u32 = 5u;
const STRANDS: u32 = 3u;
// Depth, in canvas heights, of the nearest and farthest layer.
const Z_NEAR: f32 = 0.5;
const Z_SPAN: f32 = 3.5;
// How fast the camera flies forward, in depth per second.
const FLY: f32 = 0.045;
// A cell is 6 x 8 dots (a 5 x 7 glyph and its gaps) at depth 1.
const CELL: vec2<f32> = vec2<f32>(0.027, 0.036);
// The slab the strands fall through, in rows, centered on the camera.
const PERIOD: f32 = 150.0;

fn rain_color(head: f32) -> vec3<f32> {
    let trail = vec3<f32>(0.16, 0.92, 0.38);
    let lead = vec3<f32>(0.72, 1.0, 0.8);
    return mix(trail, lead, head);
}

// One layer's light at `p`: its depth comes from the flight, its columns
// from the lap it is on.
fn rain_layer(p: vec2<f32>, t: f32, i: u32, cam: vec2<f32>) -> vec3<f32> {
    let a = aspect();
    let travel = t * FLY + f32(i) * Z_SPAN / f32(LAYERS) + g.seed * Z_SPAN;
    let lap = floor(travel / Z_SPAN);
    let z = Z_NEAR + Z_SPAN - (travel - lap * Z_SPAN);
    // Fade in far away, fade out before the layer reaches the camera.
    let fade = smoothstep(Z_NEAR, Z_NEAR + 0.45, z)
        * (1.0 - smoothstep(Z_NEAR + Z_SPAN - 0.9, Z_NEAR + Z_SPAN, z));
    if (fade <= 0.0) {
        return vec3<f32>(0.0);
    }
    let id = f32(i) * 17.31 + lap * 5.77 + g.seed * 13.0;
    let w = vec2<f32>((p.x - a * 0.5) * z, (p.y - 0.5) * z) + cam
        + vec2<f32>(hash11(id) * 40.0, 0.0);
    let c = floor(w.x / CELL.x);
    if (hash21(vec2<f32>(c, id)) < 0.3) {
        return vec3<f32>(0.0);
    }
    let fx = w.x / CELL.x - c;
    let rowf = -w.y / CELL.y;
    let row = floor(rowf);
    let fy = rowf - row;
    let speed = mix(3.5, 10.0, hash21(vec2<f32>(c, id + 1.7)));
    let trail = mix(10.0, 30.0, hash21(vec2<f32>(c, id + 3.1)));
    let phase = hash21(vec2<f32>(c, id + 5.3)) * PERIOD;

    var light = 0.0;
    var head = 0.0;
    for (var s = 0u; s < STRANDS; s = s + 1u) {
        let at = (t * speed + phase + f32(s) * PERIOD / f32(STRANDS)) % PERIOD - PERIOD * 0.5;
        // Rows grow downward, so the trail is the rows above the head.
        let d = floor(at) - row;
        if (d >= 0.0 && d < trail) {
            let b = pow(1.0 - d / trail, 1.6);
            if (b > light) {
                light = b;
                head = 1.0 - smoothstep(0.0, 2.0, d);
            }
        }
    }
    if (light <= 0.0) {
        return vec3<f32>(0.0);
    }
    // The mark in this cell changes now and then, and faster at the head.
    let cell = vec2<f32>(c * 1.37 + id, row);
    let rate = mix(0.4, 1.6, hash21(cell + 9.1)) + head * 6.0;
    let tick = floor(t * rate + hash21(cell) * 7.0);
    let gl = txt_rain_glyph(hash21(cell + vec2<f32>(tick * 0.618, tick * 1.13)));
    let dot_size = CELL.y / 8.0;
    let px = z / (g.target_size.y * dot_size);
    let q = vec2<f32>(fx * 6.0 - 0.5, fy * 8.0 - 0.5);
    let on = txt_dots(gl, q, 0.47, px);
    // Farther layers sit dimmer in the haze.
    let haze = 1.0 / (0.6 + 0.4 * z);
    return rain_color(head) * on * light * fade * haze;
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    // The camera sways on unequal periods, so near layers slide past far ones.
    let cam = vec2<f32>(
        0.42 * sin(t * 0.029 + g.seed * 5.0) + 0.17 * sin(t * 0.071 + 1.9),
        0.05 * sin(t * 0.037 + 0.7),
    );
    var col = vec3<f32>(0.0);
    for (var i = 0u; i < LAYERS; i = i + 1u) {
        col = max(col, rain_layer(p, t, i, cam));
    }
    return col;
}
