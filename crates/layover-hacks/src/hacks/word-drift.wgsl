// Word Drift: short lines from the night line glide in letter by letter
// from one side, settle into a phrase that bobs and drifts for a few
// seconds, then peel away to the other side one letter after another, and
// the next phrase lands somewhere else. The words are Layover's own (the
// GLIDE passage in text.rs). After Fontglide by Jamie Zawinski.
//
// Rule one: every phrase moves the whole time it is up, it stays for well
// under care.max_dwell, each lands in a new place, and the hack hands off
// after care.text_rotate.

const PHRASE: f32 = 14.0;
// When the letters set off, one after another, and how long they fly.
const ARRIVE_GAP: f32 = 0.11;
const ARRIVE: f32 = 1.9;
const LEAVE_AT: f32 = 9.4;
const LEAVE_GAP: f32 = 0.08;
const LEAVE: f32 = 1.7;
const MAX_LETTERS: u32 = 26u;

fn ease_out(x: f32) -> f32 {
    let c = clamp(x, 0.0, 1.0);
    return 1.0 - (1.0 - c) * (1.0 - c) * (1.0 - c);
}

fn ease_in(x: f32) -> f32 {
    let c = clamp(x, 0.0, 1.0);
    return c * c * c;
}

// Where letter `i` of phrase `n` (`n_len` letters) sits at time `tau` into
// it, and how lit it is (xy, light).
fn drift_letter(
    i: u32,
    n_len: f32,
    n: f32,
    tau: f32,
    rest: vec2<f32>,
    cw: f32,
    from_right: f32,
) -> vec3<f32> {
    let a = aspect();
    let fi = f32(i);
    let h = hash21(vec2<f32>(fi, n * 3.7));
    let h2 = hash21(vec2<f32>(fi + 9.0, n * 1.3));
    // Settled: in line, bobbing a little on its own clock.
    let bob = vec2<f32>(0.0, 0.012 * sin(tau * 1.1 + fi * 0.73));
    let home = rest + vec2<f32>(fi * cw, 0.0) + bob;
    let dir = select(-1.0, 1.0, from_right > 0.5);
    let start = vec2<f32>(
        select(-0.4, a + 0.4, from_right > 0.5) + dir * h * 0.6,
        rest.y + (h2 - 0.5) * 0.7,
    );
    // Letters set off nearest the side they come from first and leave
    // nearest the side they go out by first, so none flies through another.
    let order = select(n_len - 1.0 - fi, fi, from_right > 0.5);
    let k_in = ease_out((tau - order * ARRIVE_GAP) / ARRIVE);
    var pos = mix(start, home, k_in);
    // An arc on the way in.
    pos.y = pos.y + sin(k_in * PI) * (h - 0.5) * 0.25;
    let k_out = ease_in((tau - LEAVE_AT - order * LEAVE_GAP) / LEAVE);
    let gone = vec2<f32>(
        select(a + 0.5, -0.5, from_right > 0.5) - dir * h2 * 0.5,
        rest.y + (h - 0.5) * 0.9,
    );
    pos = mix(pos, gone, k_out);
    pos.y = pos.y + sin(k_out * PI) * (h2 - 0.5) * 0.2;
    let light = smoothstep(0.0, 0.5, k_in) * (1.0 - smoothstep(0.5, 1.0, k_out));
    return vec3<f32>(pos, light);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let a = aspect();
    let clock = t + g.seed * PHRASE * 7.0;
    let n = floor(clock / PHRASE);
    let tau = clock - n * PHRASE;
    let lines = f32(TEXT_GLIDE_LINES);
    let line = TEXT_GLIDE_FIRST + u32(n - lines * floor(n / lines));
    let len = min(txt_len(line), MAX_LETTERS);
    let fl = f32(len);
    // Size the dots so the longest phrase fits a narrow screen.
    let dot = min(0.017, 0.82 * a / (24.0 * 6.0));
    let cw = dot * 6.0;
    let gh = dot * 7.0;
    // Each phrase settles in a new place inside the margins, and drifts.
    let width = fl * cw;
    let hx = hash21(vec2<f32>(n, 1.7));
    let hy = hash21(vec2<f32>(n, 4.1));
    let free_x = max(0.0, a - width - 0.2);
    let drift = (tau - PHRASE * 0.5) * 0.012 * select(-1.0, 1.0, hx > 0.5);
    let rest = vec2<f32>(0.1 + free_x * hx + drift, 0.2 + (0.8 - gh - 0.2) * hy + gh);
    let from_right = step(0.5, hash21(vec2<f32>(n, 8.3)));
    let px = 1.0 / (g.target_size.y * dot);

    var on = 0.0;
    for (var i = 0u; i < len; i = i + 1u) {
        let gl = txt_char(line, i);
        if (gl == 0u) {
            continue;
        }
        let l = drift_letter(i, fl, n, tau, rest, cw, from_right);
        if (l.z <= 0.0) {
            continue;
        }
        // The letter's top left corner is at l.xy; dots run down from it.
        let q = vec2<f32>(p.x - l.x, l.y - p.y) / dot;
        if (q.x < -1.0 || q.x > 6.0 || q.y < -1.0 || q.y > 8.0) {
            continue;
        }
        on = max(on, txt_dots(gl, q, 0.44, px) * l.z);
    }
    let frost = vec3<f32>(0.72, 0.86, 1.0);
    return frost * on;
}
