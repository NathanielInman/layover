//! What the wear test adds up from each frame: pure counting over pixels,
//! so it is tested without a GPU.

use super::flash::Flashes;

/// A lit subpixel: at or above this after the care pass. It sits under the
/// shipped `care.max_average` (0.12): a still frame the limiter has dimmed as
/// far as it goes still averages that, so its lit subpixels are all above
/// this line.
pub const LIT: f32 = 0.10;
/// A subpixel whose lowest and highest level over a stretch are closer than
/// this has not changed in it. Over the whole stretch rather than from one
/// second to the next, so a slow drift that goes somewhere is movement and a
/// wobble in place is not.
pub const STILL: f32 = 0.03;
/// Past the budget, how many seconds longer a dwell is followed: enough to
/// show it broke the budget.
const PAST: usize = 4;

pub struct Meter {
    size: [u32; 2],
    /// The outputs as pixel ranges.
    outputs: Vec<[usize; 4]>,
    /// The frame as four levels a pixel: red, green, blue and their mean. The
    /// mean is followed like a fourth subpixel, so a still picture is still
    /// though the hue turn slowly moves its light from channel to channel.
    levels: Vec<u8>,
    frames: u32,
    /// Per level: every frame added up, and frames lit.
    sum: Vec<u32>,
    lit: Vec<u32>,
    /// Per level: the second so far, lowest and highest.
    low: Vec<u8>,
    high: Vec<u8>,
    second_empty: bool,
    /// The last seconds' lowest and highest, oldest first from `at`.
    ring: Vec<(Vec<u8>, Vec<u8>)>,
    at: usize,
    run: Vec<u8>,
    pub max_dwell_secs: u32,
    channels: [u64; 3],
    peak: u8,
    /// The highest average of any output in any frame.
    pub frame_average: f32,
    /// The most any output's average moved from one frame to the next.
    pub jump: f32,
    /// The frame that did.
    pub jump_at: u32,
    prev: Vec<f32>,
    flashes: Option<Flashes>,
}

impl Meter {
    /// `outputs` in canvas units; `fps` only for a run that plays live.
    pub fn new(
        size: [u32; 2],
        canvas: [f32; 2],
        outputs: &[[f32; 4]],
        max_dwell_secs: u32,
        fps: Option<u32>,
    ) -> Meter {
        let n = (size[0] * size[1] * 4) as usize;
        let px = |v: f32, axis: usize| {
            ((v / canvas[axis] * size[axis] as f32).round() as usize).min(size[axis] as usize)
        };
        let rects: Vec<[usize; 4]> = outputs
            .iter()
            .map(|r| [px(r[0], 0), px(r[1], 1), px(r[0] + r[2], 0), px(r[1] + r[3], 1)])
            .collect();
        let keep = (max_dwell_secs as usize + PAST).min(u8::MAX as usize);
        let output_h = outputs.iter().map(|r| r[3]).fold(f32::INFINITY, f32::min);
        Meter {
            size,
            outputs: rects,
            levels: vec![0; n],
            frames: 0,
            sum: vec![0; n],
            lit: vec![0; n],
            low: vec![u8::MAX; n],
            high: vec![0; n],
            second_empty: true,
            ring: (0..keep).map(|_| (vec![0; n], vec![0; n])).collect(),
            at: 0,
            run: vec![0; n],
            max_dwell_secs: 0,
            channels: [0; 3],
            peak: 0,
            frame_average: 0.0,
            jump: 0.0,
            jump_at: 0,
            prev: Vec::new(),
            flashes: fps.map(|f| Flashes::new(size, canvas, output_h, f)),
        }
    }

    /// One frame of RGBA rows, `stride` bytes apart.
    pub fn frame(&mut self, rgba: &[u8], stride: usize) {
        let w = self.size[0] as usize;
        let lit = (LIT * 255.0).ceil() as u8;
        // A row at a time, so each stays in the CPU's cache for all of it.
        for (y, line) in rgba.chunks(stride).take(self.size[1] as usize).enumerate() {
            let row = y * w * 4..(y + 1) * w * 4;
            let levels = &mut self.levels[row.clone()];
            for (px, o) in line.as_chunks::<4>().0.iter().zip(levels.as_chunks_mut::<4>().0) {
                let [r, g, b, _] = *px;
                *o = [r, g, b, ((r as u16 + g as u16 + b as u16 + 1) / 3) as u8];
            }
            for (v, s) in levels.iter().zip(&mut self.sum[row.clone()]) {
                *s += *v as u32;
            }
            for (v, l) in levels.iter().zip(&mut self.lit[row.clone()]) {
                *l += (*v >= lit) as u32;
            }
            for (v, l) in levels.iter().zip(&mut self.low[row.clone()]) {
                *l = (*l).min(*v);
            }
            for (v, h) in levels.iter().zip(&mut self.high[row]) {
                *h = (*h).max(*v);
            }
            let mut sums = [0u32; 3];
            for px in levels.as_chunks::<4>().0 {
                for k in 0..3 {
                    sums[k] += px[k] as u32;
                }
            }
            for k in 0..3 {
                self.channels[k] += sums[k] as u64;
            }
            self.peak = levels.iter().fold(self.peak, |p, v| p.max(*v));
        }
        let mut averages = Vec::with_capacity(self.outputs.len());
        for [x0, y0, x1, y1] in &self.outputs {
            let mut total = 0u64;
            for y in *y0..*y1 {
                let line = &self.levels[(y * w + x0) * 4..(y * w + x1) * 4];
                for [r, g, b, _] in line.as_chunks::<4>().0 {
                    total += *r as u64 + *g as u64 + *b as u64;
                }
            }
            let n = ((x1 - x0) * (y1 - y0) * 3).max(1);
            averages.push(total as f32 / n as f32 / 255.0);
        }
        for (i, a) in averages.iter().enumerate() {
            self.frame_average = self.frame_average.max(*a);
            if let Some(p) = self.prev.get(i)
                && (a - p).abs() > self.jump
            {
                (self.jump, self.jump_at) = ((a - p).abs(), self.frames);
            }
        }
        self.prev = averages;
        if let Some(f) = &mut self.flashes {
            f.frame(&self.levels);
        }
        self.second_empty = false;
        self.frames += 1;
    }

    /// A second of frames is in: follow every lit level back for as long as
    /// it has stayed lit and unchanged.
    pub fn end_second(&mut self) {
        if self.second_empty || self.ring.is_empty() {
            return;
        }
        let lit = (LIT * 255.0).ceil() as u8;
        let still = (STILL * 255.0).ceil() as u8;
        let n = self.ring.len();
        let mut longest = 0u8;
        for i in 0..self.low.len() {
            let (mut low, mut high) = (self.low[i], self.high[i]);
            let mut run = 0u8;
            if low >= lit && high - low < still {
                run = 1;
                // It can be at most a second longer than it was.
                let most = (self.run[i] as usize + 1).min(n);
                while (run as usize) < most {
                    let back = &self.ring[(self.at + n - run as usize) % n];
                    low = low.min(back.0[i]);
                    high = high.max(back.1[i]);
                    if high - low >= still {
                        break;
                    }
                    run += 1;
                }
            }
            self.run[i] = run;
            longest = longest.max(run);
        }
        self.max_dwell_secs = self.max_dwell_secs.max(longest as u32);
        let slot = &mut self.ring[self.at];
        std::mem::swap(&mut slot.0, &mut self.low);
        std::mem::swap(&mut slot.1, &mut self.high);
        self.at = (self.at + 1) % n;
        self.low.fill(u8::MAX);
        self.high.fill(0);
        self.second_empty = true;
    }

    pub fn peak(&self) -> f32 {
        self.peak as f32 / 255.0
    }

    /// Red, green and blue as shares of all light.
    pub fn share(&self) -> [f32; 3] {
        let total = self.channels.iter().sum::<u64>().max(1) as f64;
        self.channels.map(|c| (c as f64 / total) as f32)
    }

    /// Every pixel's mean red, green and blue.
    pub fn heat(&self) -> Vec<[f32; 3]> {
        let d = self.frames.max(1) as f32 * 255.0;
        let px = self.sum.as_chunks::<4>().0;
        px.iter().map(|[r, g, b, _]| [*r, *g, *b].map(|s| s as f32 / d)).collect()
    }

    /// The largest share of the run any subpixel spent lit, and the whole
    /// frame's mean share.
    pub fn duty(&self) -> (f32, f32) {
        let f = self.frames.max(1) as f64;
        let lit = || self.lit.as_chunks::<4>().0.iter().flat_map(|px| &px[..3]);
        let most = lit().copied().max().unwrap_or(0) as f64 / f;
        let n = lit().count().max(1) as f64;
        let mean = lit().map(|l| *l as u64).sum::<u64>() as f64 / n / f;
        (most as f32, mean as f32)
    }

    /// The most flashes any 10 degree field had in a second, and the frame
    /// and place.
    pub fn flashes(&self) -> (f32, (u32, [f32; 2])) {
        self.flashes.as_ref().map_or_else(Default::default, |f| (f.most, f.at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [u32; 2] = [64, 16];
    const CANVAS: [f32; 2] = [64.0, 16.0];

    /// A one-second-per-frame meter over `secs` frames drawn by `at(s, x)`.
    fn metered(secs: u32, at: impl Fn(u32, u32) -> [u8; 3]) -> Meter {
        let outputs = [[0.0, 0.0, 32.0, 16.0], [32.0, 0.0, 32.0, 16.0]];
        let mut m = Meter::new(SIZE, CANVAS, &outputs, 20, None);
        for s in 0..secs {
            let px: Vec<u8> = (0..SIZE[0] * SIZE[1])
                .flat_map(|p| {
                    let [r, g, b] = at(s, p % SIZE[0]);
                    [r, g, b, 255]
                })
                .collect();
            m.frame(&px, SIZE[0] as usize * 4);
            m.end_second();
        }
        m
    }

    #[test]
    fn a_still_channel_dwells_whatever_the_others_do() {
        let m = metered(60, |s, _| [0, if s % 2 == 0 { 0 } else { 150 }, 60]);
        assert!(m.max_dwell_secs > 20, "{}", m.max_dwell_secs);
        let m = metered(60, |s, _| [0, if s % 2 == 0 { 0 } else { 150 }, 20]);
        assert_eq!(m.max_dwell_secs, 1);
    }

    #[test]
    fn a_still_picture_dwells_though_its_hue_turns() {
        let m = metered(60, |s, _| [150 - s as u8 * 2, s as u8 * 2, 0]);
        assert!(m.max_dwell_secs > 20, "{}", m.max_dwell_secs);
    }

    #[test]
    fn a_wobble_in_place_dwells_and_a_drift_that_goes_somewhere_does_not() {
        let wobble = metered(60, |s, _| [100 + (s % 3) as u8 * 3; 3]);
        assert!(wobble.max_dwell_secs > 20, "{}", wobble.max_dwell_secs);
        let drift = metered(60, |s, _| [100 + s as u8; 3]);
        assert_eq!(drift.max_dwell_secs, 8);
    }

    /// The longest still stretch is found even when a drift leads into it.
    #[test]
    fn a_dwell_is_found_wherever_it_starts() {
        let m = metered(40, |s, _| {
            let v = if s < 15 { 100 + s * 5 } else { 175 + s % 2 };
            [v as u8; 3]
        });
        assert!(m.max_dwell_secs > 20, "{}", m.max_dwell_secs);
    }

    #[test]
    fn every_output_is_averaged_alone() {
        let m = metered(2, |_, x| [if x < 32 { 102 } else { 0 }; 3]);
        assert!((m.frame_average - 0.4).abs() < 1e-3, "{}", m.frame_average);
        assert_eq!(m.jump, 0.0);
        let m = metered(2, |s, x| [if x >= 32 && s == 1 { 51 } else { 0 }; 3]);
        assert!((m.jump - 0.2).abs() < 1e-3, "{}", m.jump);
    }

    #[test]
    fn duty_is_the_time_spent_lit() {
        let m = metered(30, |s, x| [if x < 4 && s % 3 < 2 { 100 } else { 0 }; 3]);
        assert_eq!(m.max_dwell_secs, 2);
        let (most, mean) = m.duty();
        assert!((most - 2.0 / 3.0).abs() < 1e-3 && mean < 0.06, "{most} {mean}");
    }
}
