// Turntable: a page of station notices whose lines turn on their own
// vertical axes like engines on a turntable. Every few seconds the lines
// spin out edge-on one after another, top to bottom, and spin back in
// with the next page on them. Between turns the lines sway a little in
// perspective. The words are Layover's own (the FLIP passage in text.rs,
// five lines a page). After FlipText by Jamie Zawinski.
//
// Rule one: the lines never stop swaying, every line goes dark for a
// second each time the page turns to new words with a new alignment, the
// block wanders inside its margins, and the hack hands off after
// care.text_rotate.

const LINES: u32 = 5u;
const WIDTH: f32 = 24.0;
const PAGE_T: f32 = 11.0;
// The turn: when it starts before the page ends, the gap between lines and
// how long one line takes.
const TURN_LEAD: f32 = 4.3;
const TURN_GAP: f32 = 0.34;
const TURN: f32 = 2.7;
// The share of a turn spent spinning out, and again spinning in; the rest
// (a second) the line is dark, so no dot stays lit from page to page.
const OUT: f32 = 0.3;
// Perspective: the eye's distance in canvas heights.
const EYE: f32 = 3.2;

// Left, centered or right, chosen per page.
fn turn_align(page: f32) -> f32 {
    return floor(hash21(vec2<f32>(page, 2.9)) * 2.999);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let a = aspect();
    let dot = min(0.0135, 0.8 * a / (WIDTH * 6.0));
    let cw = dot * 6.0;
    let pitch = dot * 11.0;
    let bw = WIDTH * cw;
    let bh = f32(LINES) * pitch;
    // The block wanders inside its margins on two unequal periods.
    let mx = max(0.0, (a - bw) * 0.5 - 0.08);
    let my = max(0.0, (1.0 - bh) * 0.5 - 0.06);
    let cx = a * 0.5 + mx * 0.85 * sin(t * 0.021 + g.seed * 6.0);
    let cy = 0.5 + my * 0.85 * sin(t * 0.033 + 1.1 + g.seed);
    let top = cy + bh * 0.5;
    let j = floor((top - p.y) / pitch);
    if (j < 0.0 || j >= f32(LINES)) {
        return vec3<f32>(0.0);
    }

    let clock = t + g.seed * PAGE_T * 5.0;
    let page = floor(clock / PAGE_T);
    let tau = clock - page * PAGE_T;
    // The turn: the line spins out to edge-on, stays dark for a moment,
    // then spins back in from the other edge with the next page on it.
    let prog = clamp((tau - (PAGE_T - TURN_LEAD) - j * TURN_GAP) / TURN, 0.0, 1.0);
    let way = select(-1.0, 1.0, hash21(vec2<f32>(page, 5.3)) > 0.5);
    var shown = page;
    var turn = 0.0;
    if (prog < OUT) {
        turn = way * smoothstep(0.0, 1.0, prog / OUT) * PI * 0.5;
    } else if (prog < 1.0 - OUT) {
        return vec3<f32>(0.0);
    } else {
        shown = page + 1.0;
        turn = -way * (1.0 - smoothstep(0.0, 1.0, (prog - 1.0 + OUT) / OUT)) * PI * 0.5;
    }
    let sway = 0.2 * sin(t * 0.13 + j * 0.55) + 0.08 * sin(t * 0.29 + j * 1.7);
    let ang = turn + sway;

    // Back from the screen onto the line's own plane, turned by `ang`.
    let local = vec2<f32>(p.x - cx, p.y - (top - (j + 0.5) * pitch));
    let c = cos(ang);
    let s = sin(ang);
    let den = EYE * c - local.x * s;
    if (den <= 0.02) {
        return vec3<f32>(0.0);
    }
    let u = local.x * EYE / den;
    let depth = EYE + u * s;
    let v = local.y * depth / EYE;

    let pages = f32(TEXT_FLIP_LINES / LINES);
    let pg = shown - pages * floor(shown / pages);
    let line = TEXT_FLIP_FIRST + u32(pg) * LINES + u32(j);
    let n = f32(txt_len(line));
    let align = turn_align(shown);
    let x0 = -bw * 0.5 + align * 0.5 * (bw - n * cw);
    let x = (u - x0) / dot;
    let ci = floor(x / 6.0);
    if (ci < 0.0 || ci >= n) {
        return vec3<f32>(0.0);
    }
    let gl = txt_char(line, u32(ci));
    let q = vec2<f32>(x - ci * 6.0, 3.5 - v / dot);
    let px = depth / (EYE * g.target_size.y * dot * max(abs(c), 0.15));
    let on = txt_dots(gl, q, 0.45, px);
    // A line turned away catches less light,
    // and one nearly edge-on fades out rather than popping away.
    let shade = (0.45 + 0.55 * abs(c)) * (1.0 - smoothstep(0.75, 1.0, abs(turn) / (PI * 0.5)));
    let warm = vec3<f32>(0.95, 0.88, 0.74);
    return warm * on * shade;
}
