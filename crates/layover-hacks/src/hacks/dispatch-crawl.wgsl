// Dispatch Crawl: a dispatch from the night line in the dot font, crawling
// up a plane tipped back toward a vanishing point above the screen and
// fading into the distance, over a few dim drifting stars. The words are
// Layover's own (the CRAWL passage in text.rs). After Starwars by Jamie
// Zawinski and Claudio Matsuoka.
//
// Rule one: the text never stops crawling, the whole plane wanders slowly
// from side to side, the stars drift and stay under the lit line, and the
// hack hands off after care.text_rotate.

// Where the plane meets the sky, in canvas heights from the bottom.
const HORIZON: f32 = 1.02;
// Dots per canvas height at the bottom of the screen.
const SCALE: f32 = 112.0;
// A character is 6 dots wide; a line is 11 dots deep (7 and a gap).
const CHAR_W: f32 = 6.0;
const LINE_D: f32 = 11.0;
// How fast the plane crawls, in dots per second.
const CRAWL: f32 = 3.2;

fn crawl_stars(p: vec2<f32>, t: f32) -> f32 {
    let q = (p + vec2<f32>(t * 0.004, t * 0.0013)) * 38.0;
    let c = floor(q);
    let h = hash22(c + 7.0);
    if (hash21(c + 3.3) > 0.12) {
        return 0.0;
    }
    let d = length(fract(q) - h);
    let twinkle = 0.6 + 0.4 * sin(t * (0.5 + h.x) + h.y * TAU);
    return (1.0 - smoothstep(0.0, 0.06, d)) * 0.22 * twinkle;
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let a = aspect();
    // The crawl wanders across the canvas on two unequal periods.
    let room = max(0.0, a * 0.5 - 0.85);
    let cx = a * 0.5 + room * (0.7 * sin(t * 0.017 + g.seed * 6.0) + 0.3 * sin(t * 0.043));
    var col = vec3<f32>(crawl_stars(p, t));
    let dy = HORIZON - p.y;
    if (dy <= 0.04) {
        return col;
    }
    // On the plane: across and away, in dots.
    let u = (p.x - cx) * SCALE / dy;
    let v = SCALE / dy;
    let along = t * CRAWL - v + g.seed * 300.0;
    let lines = f32(TEXT_CRAWL_LINES);
    let k = floor(along / LINE_D);
    let line = TEXT_CRAWL_FIRST + u32(((k % lines) + lines) % lines);
    let f = along - k * LINE_D - 2.0;
    let n = f32(txt_len(line));
    let x = u + n * CHAR_W * 0.5;
    let ci = floor(x / CHAR_W);
    if (ci < 0.0 || ci >= n) {
        return col;
    }
    let gl = txt_char(line, u32(ci));
    // One pixel in dots: the plane is squeezed most along its depth.
    let px = SCALE / (dy * dy * g.target_size.y);
    let on = txt_dots(gl, vec2<f32>(x - ci * CHAR_W, f), 0.46, px);
    // The far end fades out before the letters crowd together.
    let near = smoothstep(0.24, 0.62, dy);
    let gold = vec3<f32>(1.0, 0.82, 0.38);
    return max(col, gold * on * near);
}
