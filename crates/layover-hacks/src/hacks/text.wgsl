// Tier T: what a text-heavy hack gets besides the prelude. The Departure
// Board's 5 x 7 dot font (`FONT`, with the rain's own marks from
// `RAIN_FIRST`) and Layover's own lines from `text.rs` (`TEXT_START`,
// `TEXT_PACKED`, `TEXT_<NAME>_FIRST` and `TEXT_<NAME>_LINES`). Text hacks
// draw these lines or strings they make up, never anything from the desk.

// Characters in a line of the text library.
fn txt_len(line: u32) -> u32 {
    return TEXT_START[line + 1u] - TEXT_START[line];
}

// The glyph of character `k` of a line: the space past its end.
fn txt_char(line: u32, k: u32) -> u32 {
    if (k >= txt_len(line)) {
        return 0u;
    }
    let i = TEXT_START[line] + k;
    return (TEXT_PACKED[i / 4u] >> ((i % 4u) * 8u)) & 0xffu;
}

// Whether a glyph lights dot `x` (0..4 left to right), `y` (0..6 top down).
fn txt_bit(gl: u32, x: i32, y: i32) -> bool {
    if (x < 0 || x > 4 || y < 0 || y > 6) {
        return false;
    }
    return ((FONT[gl * 7u + u32(y)] >> u32(4 - x)) & 1u) == 1u;
}

// How much of a glyph's 35 dots are lit, 0..1.
fn txt_density(gl: u32) -> f32 {
    var n = 0u;
    for (var y = 0u; y < 7u; y = y + 1u) {
        n = n + countOneBits(FONT[gl * 7u + y]);
    }
    return f32(n) / 35.0;
}

// Coverage of a glyph at `q` in dot units (x 0..5 across, y 0..7 down) as
// round dots of radius `r` (0.5 joins them into strokes). `px` is one
// screen pixel in dot units: the edge softens with it, and once a dot is
// smaller than a pixel or two the glyph fades to its mean density so far
// or tiny text shimmers as a soft tone instead of aliasing.
fn txt_dots(gl: u32, q: vec2<f32>, r: f32, px: f32) -> f32 {
    if (q.x < -0.5 || q.x > 5.5 || q.y < -0.5 || q.y > 7.5) {
        return 0.0;
    }
    let cell = floor(q);
    var on = 0.0;
    if (txt_bit(gl, i32(cell.x), i32(cell.y))) {
        let d = length(fract(q) - 0.5);
        let soft = 0.5 * px + 0.03;
        on = 1.0 - smoothstep(r - soft, r + soft, d);
    }
    let blur = smoothstep(0.45, 1.2, px);
    if (blur <= 0.0) {
        return on;
    }
    let inside = step(0.0, q.x) * step(q.x, 5.0) * step(0.0, q.y) * step(q.y, 7.0);
    return mix(on, inside * txt_density(gl) * PI * r * r, blur);
}

// A glyph for the rain: one of the signal marks, or now and then a digit.
fn txt_rain_glyph(h: f32) -> u32 {
    if (h < 0.18) {
        return 27u + u32(h / 0.18 * 9.99);
    }
    return RAIN_FIRST + u32((h - 0.18) / 0.82 * (f32(RAIN_GLYPHS) - 0.01));
}
