//! Flashes: the spec's promise that no hack strobes, measured. This is WCAG
//! 2.3.1's general and red flash thresholds: no more than three flashes in
//! any second over a quarter of any 10 degree field.
//!
//! What is followed is each field's mean. A quarter of it going up by `SWING`
//! moves the mean by a quarter of that, whatever the quarter's shape. Places
//! that go up while others go down (beads tumbling, letters flying past, fine
//! stripes sliding) cancel out: that is movement, which WCAG's "concurrently"
//! and its exception for fine balanced patterns leave out too.

/// The relative luminance a place has to swing by to count. WCAG's is a tenth
/// of the brightest white on the screen. The care pass never shows one: its
/// brightest color (drive 0.60 in red and green, the white cap in blue) has a
/// luminance of 0.30, and eyes in a dark room settle on that, so a tenth of
/// it counts here. A swing too dim for this that covers a whole output is
/// `MAX_JUMP`'s to catch.
pub const SWING: f32 = 0.03;
/// The swing in saturated red that counts: WCAG's 20 of 320, scaled the same.
pub const RED_SWING: f32 = 0.02;
/// The share of a field that has to flash.
pub const SHARE: f32 = 0.25;
/// Flashes a second that are allowed. A flash is a swing and the swing back.
pub const ALLOWED: f32 = 3.0;
/// The swings remembered, enough for a strobe at a frame up, a frame down.
const KEPT: usize = 32;
/// Cells in an output's height, which fields are made of.
const CELLS: f32 = 24.0;
/// WCAG's stand-in for a 10 degree field, 341 x 256 px on a 1024 x 768
/// screen, in cells: 4/9 of an output's height wide, a third tall.
const FIELD: [usize; 2] = [11, 8];

#[derive(Clone, Copy, Default)]
struct Swings {
    /// The extremes since the last swing, and which way that one went.
    low: f32,
    high: f32,
    rising: Option<bool>,
    /// The frames of the last swings, a ring ending before `next`.
    at: [u32; KEPT],
    next: usize,
    seen: usize,
}

impl Swings {
    /// The swings of `by` or more in the second up to `now`.
    fn step(&mut self, v: f32, by: f32, now: u32, fps: u32) -> usize {
        self.low = self.low.min(v);
        self.high = self.high.max(v);
        let up = v - self.low >= by && self.rising != Some(true);
        let down = self.high - v >= by && self.rising != Some(false);
        if up || down {
            self.rising = Some(up);
            (self.low, self.high) = (v, v);
            self.at[self.next] = now;
            self.next = (self.next + 1) % KEPT;
            self.seen = (self.seen + 1).min(KEPT);
        } else if self.rising == Some(true) {
            // Only the way back counts now.
            self.low = v;
        } else if self.rising == Some(false) {
            self.high = v;
        }
        (1..=self.seen).take_while(|b| now - self.at[(self.next + KEPT - b) % KEPT] < fps).count()
    }
}

pub struct Flashes {
    fps: u32,
    frame: u32,
    grid: [usize; 2],
    /// How many places a field fits across and down.
    fields: [usize; 2],
    /// Each pixel column's and row's cell.
    col: Vec<usize>,
    row: Vec<usize>,
    /// Pixels per cell.
    count: Vec<f32>,
    /// Per field: luminance and saturated red.
    swings: Vec<[Swings; 2]>,
    /// Display levels as linear light.
    linear: [f32; 256],
    /// The most flashes any field had in any second.
    pub most: f32,
    /// The frame and the field's corner they were in, in shares of the canvas.
    pub at: (u32, [f32; 2]),
}

impl Flashes {
    /// `output_h` is the shortest output's height in canvas units.
    pub fn new(size: [u32; 2], canvas: [f32; 2], output_h: f32, fps: u32) -> Flashes {
        let cell = output_h / CELLS;
        // Never more cells than pixels, or some would be empty.
        let grid =
            [0, 1].map(|k| ((canvas[k] / cell).round() as usize).clamp(1, size[k].max(1) as usize));
        let axis = |n: u32, g: usize| -> Vec<usize> {
            (0..n as usize).map(|i| i * g / n as usize).collect()
        };
        let (col, row) = (axis(size[0], grid[0]), axis(size[1], grid[1]));
        let mut count = vec![0.0; grid[0] * grid[1]];
        for y in &row {
            for x in &col {
                count[y * grid[0] + x] += 1.0;
            }
        }
        let fields = [0, 1].map(|k| grid[k].saturating_sub(FIELD[k]) + 1);
        Flashes {
            fps,
            frame: 0,
            grid,
            fields,
            col,
            row,
            count,
            swings: vec![[Swings::default(); 2]; fields[0] * fields[1]],
            linear: std::array::from_fn(|i| {
                let v = i as f32 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            }),
            most: 0.0,
            at: (0, [0.0; 2]),
        }
    }

    /// One frame of tight rows, red, green, blue and anything.
    pub fn frame(&mut self, levels: &[u8]) {
        let [gw, gh] = self.grid;
        let w = self.col.len();
        let mut sums = vec![[0f32; 3]; gw * gh];
        for (y, line) in levels.chunks_exact(w * 4).enumerate() {
            let cells = &mut sums[self.row[y] * gw..][..gw];
            for (px, c) in line.as_chunks::<4>().0.iter().zip(&self.col) {
                for k in 0..3 {
                    cells[*c][k] += self.linear[px[k] as usize];
                }
            }
        }
        // Summed over everything above and to the left, so a field is four
        // lookups.
        let mut table = vec![[0f32; 2]; (gw + 1) * (gh + 1)];
        for y in 0..gh {
            let mut line = [0f32; 2];
            for x in 0..gw {
                let i = y * gw + x;
                let [r, g, b] = sums[i].map(|c| c / self.count[i]);
                line[0] += 0.2126 * r + 0.7152 * g + 0.0722 * b;
                // WCAG calls a color a saturated red from four fifths red.
                line[1] += if r >= 0.8 * (r + g + b) { (r - g - b).max(0.0) } else { 0.0 };
                for k in 0..2 {
                    table[(y + 1) * (gw + 1) + x + 1][k] = table[y * (gw + 1) + x + 1][k] + line[k];
                }
            }
        }
        let (fw, fh) = (FIELD[0].min(gw), FIELD[1].min(gh));
        for y in 0..self.fields[1] {
            for x in 0..self.fields[0] {
                let corner = |cx: usize, cy: usize| table[cy * (gw + 1) + cx];
                let (a, b) = (corner(x, y), corner(x + fw, y));
                let (c, d) = (corner(x, y + fh), corner(x + fw, y + fh));
                let field = &mut self.swings[y * self.fields[0] + x];
                for (k, by) in [SWING, RED_SWING].into_iter().enumerate() {
                    let v = (d[k] - b[k] - c[k] + a[k]) / (FIELD[0] * FIELD[1]) as f32;
                    if self.frame == 0 {
                        (field[k].low, field[k].high) = (v, v);
                    }
                    let n = field[k].step(v, by * SHARE, self.frame, self.fps) as f32 / 2.0;
                    if n > self.most {
                        self.most = n;
                        self.at = (self.frame, [x as f32 / gw as f32, y as f32 / gh as f32]);
                    }
                }
            }
        }
        self.frame += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [u32; 2] = [64, 36];

    /// 4 s at 30 fps of what `at(second, x, y)` draws.
    fn most(at: impl Fn(f32, u32, u32) -> [u8; 3]) -> f32 {
        let mut f = Flashes::new(SIZE, [2560.0, 1440.0], 1440.0, 30);
        for i in 0..120 {
            let px: Vec<u8> = (0..SIZE[0] * SIZE[1])
                .flat_map(|p| {
                    let [r, g, b] = at(i as f32 / 30.0, p % SIZE[0], p / SIZE[0]);
                    [r, g, b, 0]
                })
                .collect();
            f.frame(&px);
        }
        f.most
    }

    /// A strobe at `hz` over the left `part` of the screen.
    fn strobe(hz: f32, level: u8, part: f32) -> f32 {
        most(|t, x, _| {
            let on = (t * hz).fract() < 0.5 && (x as f32) < part * SIZE[0] as f32;
            [if on { level } else { 0 }; 3]
        })
    }

    #[test]
    fn strobes_count_and_slow_or_faint_ones_do_not() {
        assert!(strobe(8.0, 89, 1.0) >= 7.5);
        assert!(strobe(4.0, 60, 1.0) > ALLOWED);
        // A column an eighth of the screen wide is half a field.
        assert!(strobe(8.0, 89, 0.125) > ALLOWED);
        assert!(strobe(2.0, 150, 1.0) <= ALLOWED);
        assert_eq!(strobe(8.0, 20, 1.0), 0.0);
    }

    #[test]
    fn a_red_strobe_of_even_luminance_counts() {
        let n = most(|t, _, _| if (t * 8.0).fract() < 0.5 { [150, 0, 0] } else { [0, 84, 0] });
        assert!(n > ALLOWED, "{n}");
    }

    #[test]
    fn things_moving_past_do_not_count() {
        let n = most(|t, x, y| {
            let (x, y) = (x as f32 / 4.0 - t * 6.0, y as f32 / 4.0);
            [if (x.floor() + y.floor()).rem_euclid(2.0) < 1.0 { 89 } else { 0 }; 3]
        });
        assert!(n <= ALLOWED, "{n}");
    }
}
