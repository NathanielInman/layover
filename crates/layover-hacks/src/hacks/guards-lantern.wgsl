// Guard's Lantern: a guard's lantern searches a dark platform, and your
// pictures show only where its light falls. After Spotlight by Rick Schultz.
//
// The reference Tier I hack (`pictures: Some(...)`): on ultrawides it tiles up
// to four gallery bays side by side so portraits stand at full height while
// landscapes pan gently inside their bay, crossfading one bay at a time.
// "Picture hacks" in docs/hacks-catalog.md walks through it.

// A lantern's pool of light, in canvas heights.
const POOL: f32 = 0.23;
// The picture's level away from every lantern.
const AMBIENT: f32 = 0.025;

// How many gallery bays fit across the canvas, capped by the pool size once known.
fn bay_count() -> i32 {
    let want = i32(clamp(round(aspect() / 0.9), 1.0, 4.0));
    if (pics.count >= 1.0) {
        return min(want, max(i32(pics.count), 1));
    }
    return want;
}

// Picture `k` inside its gallery bay, gently breathing and drifting so nothing
// lit sits still.
fn draw_in_bay(
    k: i32,
    p: vec2<f32>,
    t: f32,
    bay_cx: f32,
    bay_w: f32,
    multi: bool,
) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let a = pic_aspect(k);
    let margin = select(0.0, 0.03, multi);
    let inner_w = max(bay_w - 2.0 * margin, 0.1);
    let phase = f32(k) * 1.7 + g.seed * TAU;
    let breathe = 1.0 + 0.03 * sin(t * 0.037 + phase);
    let target_h = select(clamp(pic_cover(k), 1.06, 1.35), 1.06, multi);
    let h = target_h * breathe;
    let pic_w = h * a;
    let slack_x = abs(pic_w - inner_w) * 0.5;
    let slack_y = max(h - 1.0, 0.0) * 0.5;
    let drift = vec2<f32>(sin(t * 0.043 + phase), sin(t * 0.057 + phase * 1.3));
    let center = vec2<f32>(bay_cx, 0.5) + vec2<f32>(slack_x * 0.85, slack_y * 0.85) * drift;
    let uv = pic_uv(k, p, center, h);
    var col = pic(k, uv, h);
    if (multi) {
        let frame =
            pic_inside(k, uv, 0.025) * smoothstep(0.0, 0.025, inner_w * 0.5 - abs(p.x - bay_cx));
        col = col * frame;
    }
    return col;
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
    let newest = pic_newest();
    var picture = vec3<f32>(0.0);
    if (newest >= 0) {
        let n_bays = bay_count();
        let bay_w = aspect() / f32(n_bays);
        let b = clamp(i32(floor(p.x / bay_w)), 0, n_bays - 1);
        if (newest >= b) {
            let bay_cx = (f32(b) + 0.5) * bay_w;
            let multi = n_bays > 1;
            let rem = (newest - b) % n_bays;
            let k = newest - rem;
            let prev = k - n_bays;
            let cur = draw_in_bay(k, p, t, bay_cx, bay_w, multi);
            if (pic_has(prev) && pics.fade > 0.0) {
                let was = draw_in_bay(prev, p, t, bay_cx, bay_w, multi);
                let mix_t = smoothstep(0.0, 1.0, pic_age(k, t) / pics.fade);
                picture = mix(was, cur, mix_t);
            } else if (pics.fade > 0.0) {
                let mix_t = smoothstep(0.0, 1.0, pic_age(k, t) / min(pics.fade, 1.5));
                picture = cur * mix_t;
            } else {
                picture = cur;
            }
        }
    }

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
