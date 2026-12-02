//! The wear test (rule five): render a hack headless through the same
//! limiter and care pass the saver uses and add up the light every subpixel
//! gives off. See "The wear test" in `docs/design.md`.

pub mod flash;
pub mod meter;

use crate::Hack;
use crate::gpu::Gpu;
use crate::renderer::{CareSettings, Frame, Placement, Renderer};
use anyhow::{Context, Result};
use layover_core::config::Care;
use meter::Meter;
use std::path::Path;
use std::sync::OnceLock;

pub use meter::{LIT, STILL};

/// Bump when the test measures something else, so cached results go stale.
pub const VERSION: u32 = 2;
/// No channel may carry more than this share of the light.
pub const MAX_SHARE: f32 = 0.40;
/// The limiter adds up fixed-point levels before the care pass rounds to 8
/// bits: a sliver over the line is not a failure.
pub const AVERAGE_SLACK: f32 = 0.005;
/// The most a whole output's average may move in one frame at `LIVE_FPS`: a
/// sixth of what the limiter allows it. A bigger step is seen as a blink of
/// the room, even when no one place flashes.
pub const MAX_JUMP: f32 = 0.02;
/// Light evens out over a whole turn (`care.rotate`), not sooner: shorter
/// runs are not held to `Budget::max_uneven`.
pub const EVEN_SECS: u32 = 600;
/// The shipped `power.fps`, which a live run plays at.
pub const LIVE_FPS: u32 = 30;

/// What a result was measured from: the hack, every shader and the code it
/// is drawn and measured with, this test's version and the care values it
/// answers to. A different key means the result is stale.
pub fn key(hack: &Hack, care: &Care) -> String {
    static SHARED: OnceLock<String> = OnceLock::new();
    let shared = SHARED.get_or_init(|| {
        crate::thumbs::fnv(&[
            crate::renderer::shared_source_key().as_bytes(),
            include_bytes!("renderer.rs"),
            include_bytes!("mesh.rs"),
            include_bytes!("polyhedra.rs"),
            include_bytes!("wear.rs"),
            include_bytes!("wear/meter.rs"),
            include_bytes!("wear/flash.rs"),
        ])
    });
    // Not `{:?}` of the hack: a custom mesh is a function, which prints as
    // an address that changes every run.
    let spec = format!(
        "{:?}{:?}{:?}{:?}{:?}{:?}",
        (hack.text_heavy, hack.hue_turn, hack.board, hack.raymarch),
        hack.feedback,
        hack.particles,
        hack.lines,
        hack.mesh.map(|m| (m.cull, m.draws.iter().map(|d| d.instances).collect::<Vec<_>>())),
        hack.pictures,
    );
    let care = format!(
        "{:?}",
        (
            (care.max_drive, care.max_average, care.max_dwell, care.max_white),
            (care.orbit, care.hue_cycle, care.max_hot_spot),
        )
    );
    crate::thumbs::fnv(&[
        shared.as_bytes(),
        hack.id.as_bytes(),
        hack.source.as_bytes(),
        spec.as_bytes(),
        care.as_bytes(),
        &VERSION.to_le_bytes(),
    ])
}

#[derive(Clone, Debug)]
pub struct Budget {
    pub max_average: f32,
    pub max_dwell_secs: u32,
    pub max_hot_spot: f32,
    pub max_share: f32,
    pub max_drive: f32,
}

impl Budget {
    pub fn from_care(c: &Care) -> Budget {
        Budget {
            max_average: c.max_average,
            max_dwell_secs: c.max_dwell.0.as_secs() as u32,
            max_hot_spot: c.max_hot_spot,
            max_share: MAX_SHARE,
            max_drive: c.max_drive,
        }
    }

    /// How far any subpixel's average may sit above the whole frame's: half
    /// of what the hottest area may reach, so a frame that is lit all over
    /// has room and one place relit over and over in the dark does not.
    pub fn max_uneven(&self) -> f32 {
        self.max_hot_spot / 2.0
    }
}

/// The outputs a hack is drawn across.
#[derive(Clone, Debug, PartialEq)]
pub struct Desk {
    pub name: String,
    /// The canvas in logical pixels, the bounding box of the outputs.
    pub canvas: [f32; 2],
    /// Each output's x, y, width and height on it.
    pub outputs: Vec<[f32; 4]>,
}

impl Desk {
    pub fn new(name: &str, outputs: &[[f32; 4]]) -> Desk {
        let canvas = outputs
            .iter()
            .fold([1.0f32, 1.0], |c, r| [c[0].max(r[0] + r[2]), c[1].max(r[1] + r[3])]);
        Desk { name: name.into(), canvas, outputs: outputs.to_vec() }
    }

    pub fn single(w: f32, h: f32) -> Desk {
        Desk::new(&format!("{w}x{h}"), &[[0.0, 0.0, w, h]])
    }

    /// The G9: two 2560 x 1440 outputs side by side.
    pub fn g9() -> Desk {
        let [w, h] = [2560.0, 1440.0];
        Desk::new("G9", &[[0.0, 0.0, w, h], [w, 0.0, w, h]])
    }

    /// Two 2560 x 1440 outputs, one above the other.
    pub fn stacked() -> Desk {
        let [w, h] = [2560.0, 1440.0];
        Desk::new("stacked", &[[0.0, 0.0, w, h], [0.0, h, w, h]])
    }

    /// A size in the canvas's shape with about `pixels` pixels, never more
    /// than the canvas has.
    pub fn size_of(&self, pixels: f32) -> [u32; 2] {
        let k = (pixels / (self.canvas[0] * self.canvas[1])).sqrt().min(1.0);
        self.canvas.map(|c| ((c * k).round() as u32).max(1))
    }
}

/// How a run plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// A frame a second or so for a long time: how light adds up. Frames
    /// fall at uneven moments, so a pattern that repeats every second or
    /// half second is not caught at the same point every time. A stateful
    /// hack takes its frames exactly a second apart: its steps per frame are
    /// capped, and a longer step is another simulation.
    Sparse,
    /// `LIVE_FPS`, as shipped: every frame's average, dwell from every
    /// frame, flashes, and stateful hacks at the steps they really take.
    Live,
}

/// One stretch of a hack on one desk.
#[derive(Clone, Debug)]
pub struct Run {
    pub desk: Desk,
    /// The size the hack is drawn and measured at.
    pub size: [u32; 2],
    pub seconds: u32,
    pub pace: Pace,
    pub seed: f32,
    /// Hack seconds at the first frame. The saver starts anywhere in the
    /// first 1000.
    pub start: f32,
}

impl Run {
    pub fn sparse(desk: Desk, pixels: f32, seconds: u32) -> Run {
        let size = desk.size_of(pixels);
        Run { desk, size, seconds, pace: Pace::Sparse, seed: 0.37, start: 0.0 }
    }

    pub fn live(desk: Desk, pixels: f32, seconds: u32) -> Run {
        Run { pace: Pace::Live, ..Run::sparse(desk, pixels, seconds) }
    }

    pub fn seeded(self, seed: f32, start: f32) -> Run {
        Run { seed, start, ..self }
    }
}

/// What `cargo test` puts every hack through: it has to fit a software
/// renderer. The long run measures how light adds up, the live runs what a
/// person in the room sees, from two starts, and the rest other shapes.
pub fn ci_runs() -> Vec<Run> {
    const HOUR: f32 = 256.0 * 72.0;
    // Large enough to keep a hairline lit, for what stalls on one.
    const TURN: f32 = 320.0 * 180.0;
    const LIVE: f32 = 640.0 * 180.0;
    vec![
        Run::sparse(Desk::g9(), HOUR, 3600),
        Run::sparse(Desk::single(2560.0, 1440.0), TURN, 600).seeded(0.13, 300.0),
        Run::sparse(Desk::single(1440.0, 2560.0), TURN, 600).seeded(0.62, 600.0),
        Run::sparse(Desk::stacked(), TURN, 600).seeded(0.91, 1000.0),
        Run::live(Desk::g9(), LIVE, 40).seeded(0.37, 30.0),
        Run::live(Desk::g9(), LIVE, 40).seeded(0.81, 941.0),
    ]
}

/// What `layover wear` runs: `minutes` long on this desk, then live at the
/// size the saver draws at (`render_scale`), from three starts.
pub fn desk_runs(desk: &Desk, minutes: u32, render_scale: f32) -> Vec<Run> {
    let px = desk.canvas[0] * desk.canvas[1] * render_scale * render_scale;
    // Two million pixels is 5120 x 1440 at the shipped scale; more only
    // costs time and memory.
    let live = px.min(2.0e6);
    // The long run too: thin lines lose light in a small picture.
    let mut runs = vec![Run::sparse(desk.clone(), live, minutes * 60)];
    for (seed, start) in [(0.37, 30.0), (0.81, 941.0), (0.08, 517.0)] {
        runs.push(Run::live(desk.clone(), live, 40).seeded(seed, start));
    }
    runs
}

#[derive(Clone, Debug)]
pub struct WearReport {
    pub hack: &'static str,
    pub desk: String,
    pub pace: Pace,
    pub seconds: u32,
    pub size: [u32; 2],
    /// Mean level over every pixel and frame, 0..1.
    pub average: f32,
    /// The highest average any output had in any frame.
    pub frame_average: f32,
    /// Longest run of seconds any subpixel, or any pixel's mean, stayed lit
    /// and unchanged.
    pub max_dwell_secs: u32,
    /// The highest per-pixel mean level.
    pub hot_spot: f32,
    /// How far the highest subpixel mean sits above the whole frame's.
    pub uneven: f32,
    /// The largest share of the run any subpixel was lit, and the frame's
    /// mean share.
    pub duty: f32,
    pub mean_duty: f32,
    /// Red, green and blue as shares of all light.
    pub share: [f32; 3],
    /// The brightest subpixel seen, 0..1.
    pub peak: f32,
    /// The most flashes any 10 degree field had in a second (live runs).
    pub flashes: f32,
    /// Hack seconds and the place on the canvas, 0..1, where that was.
    pub flash_at: (f32, [f32; 2]),
    /// The most an output's average moved in one frame (live runs).
    pub jump: f32,
    /// Hack seconds where it did.
    pub jump_at: f32,
    /// Per-pixel mean level, row by row.
    pub heat: Vec<f32>,
}

impl WearReport {
    /// Every budget this run broke, as sentences.
    pub fn failures(&self, b: &Budget) -> Vec<String> {
        let mut out = Vec::new();
        // The whole run's average can't pass a budget every frame holds, so
        // only the frames are checked.
        if self.frame_average > b.max_average + AVERAGE_SLACK {
            out.push(format!(
                "a frame's average level reached {:.3} on one output, over {:.3}",
                self.frame_average, b.max_average
            ));
        }
        if self.max_dwell_secs > b.max_dwell_secs {
            out.push(format!(
                "a place stayed lit and unchanged for {}s, over {}s",
                self.max_dwell_secs, b.max_dwell_secs
            ));
        }
        if self.peak > b.max_drive + 1.0 / 255.0 {
            out.push(format!("a subpixel reached {:.3}, over {:.3}", self.peak, b.max_drive));
        }
        match self.pace {
            // A live run is too short for light to even out.
            Pace::Live => {
                if self.flashes > flash::ALLOWED {
                    out.push(format!(
                        "a quarter of a 10 degree field flashed {:.1} times in a second, over {:.0} (at {:.1}s, {:.0}% across and {:.0}% down)",
                        self.flashes,
                        flash::ALLOWED,
                        self.flash_at.0,
                        self.flash_at.1[0] * 100.0,
                        self.flash_at.1[1] * 100.0,
                    ));
                }
                if self.jump > MAX_JUMP {
                    out.push(format!(
                        "an output's average moved {:.3} in one frame, over {MAX_JUMP:.3} (at {:.1}s)",
                        self.jump, self.jump_at
                    ));
                }
            }
            Pace::Sparse => {
                if self.hot_spot > b.max_hot_spot {
                    out.push(format!(
                        "the hottest area averaged {:.3}, over {:.3}",
                        self.hot_spot, b.max_hot_spot
                    ));
                }
                if self.seconds >= EVEN_SECS && self.uneven > b.max_uneven() {
                    out.push(format!(
                        "a subpixel averaged {:.3} more than the frame, over {:.3}: the same place is lit again and again",
                        self.uneven,
                        b.max_uneven()
                    ));
                }
                for (name, s) in ["red", "green", "blue"].iter().zip(self.share) {
                    if s > b.max_share {
                        out.push(format!(
                            "{name} carried {:.0}% of the light, over {:.0}%",
                            s * 100.0,
                            b.max_share * 100.0
                        ));
                    }
                }
            }
        }
        out
    }

    pub fn summary(&self) -> String {
        let seen = match self.pace {
            Pace::Sparse => format!(
                "hottest area {:.1}%, uneven {:.1}%, lit {:.0}% (mean {:.0}%), R·G·B {:.0}·{:.0}·{:.0}%",
                self.hot_spot * 100.0,
                self.uneven * 100.0,
                self.duty * 100.0,
                self.mean_duty * 100.0,
                self.share[0] * 100.0,
                self.share[1] * 100.0,
                self.share[2] * 100.0,
            ),
            Pace::Live => {
                format!("flashes {:.1}/s, frame jump {:.2}%", self.flashes, self.jump * 100.0)
            }
        };
        format!(
            "{}: average {:.1}%, brightest frame {:.1}%, longest lit dwell {}s, {seen}, peak {:.0}% ({} {}s at {}×{})",
            self.hack,
            self.average * 100.0,
            self.frame_average * 100.0,
            self.max_dwell_secs,
            self.peak * 100.0,
            self.desk,
            self.seconds,
            self.size[0],
            self.size[1],
        )
    }

    /// Write the heat map as a PNG at least `width` pixels wide, every test
    /// pixel a whole number of them.
    pub fn write_heat_png(&self, path: &Path, width: u32) -> Result<()> {
        let [w, h] = self.size;
        let scale = width.div_ceil(w.max(1)).max(1);
        let (sw, sh) = (w * scale, h * scale);
        let mut data = Vec::with_capacity((sw * sh * 3) as usize);
        for y in 0..sh {
            for x in 0..sw {
                let v = self.heat[((y / scale) * w + x / scale) as usize];
                data.extend_from_slice(&ramp(v / 0.4));
            }
        }
        let file =
            std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), sw, sh);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(&data)?;
        Ok(())
    }
}

/// Black, plum, mauve, amber, white: more heat, more wear.
fn ramp(x: f32) -> [u8; 3] {
    const STOPS: [[f32; 3]; 5] = [
        [0.0, 0.0, 0.0],
        [59.0, 31.0, 74.0],
        [180.0, 142.0, 173.0],
        [235.0, 203.0, 139.0],
        [255.0, 255.0, 255.0],
    ];
    let x = x.clamp(0.0, 1.0) * 4.0;
    let i = (x.floor() as usize).min(3);
    let f = x - i as f32;
    let (a, b) = (STOPS[i], STOPS[i + 1]);
    [0, 1, 2].map(|k| (a[k] + (b[k] - a[k]) * f).round() as u8)
}

/// Render `hack` the way `run` says and measure it. `budget` only says how
/// long a dwell is worth following.
pub fn run(
    gpu: &Gpu,
    hack: &'static Hack,
    care: &CareSettings,
    budget: &Budget,
    run: &Run,
) -> Result<WearReport> {
    let Run { desk, size, seconds, pace, seed, start } = run;
    let (size, live) = (*size, *pace == Pace::Live);
    let device = &gpu.device;
    let mut renderer = Renderer::new(device, &gpu.queue, care.clone());
    renderer.resize(desk.canvas, size);
    renderer.set_outputs(&desk.outputs);
    renderer.reset_limiter();
    renderer.reset_state();
    renderer.prepare(hack)?;
    if hack.board {
        renderer.set_board(&crate::board::BoardData::sample());
    }

    let format = wgpu::TextureFormat::Rgba8Unorm;
    let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("wear"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let stride = (size[0] * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("wear readback"),
        size: (stride * size[1]) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let place = Placement { rect: [0.0, 0.0, desk.canvas[0], desk.canvas[1]], px: size };

    let mut meter = Meter::new(
        size,
        desk.canvas,
        &desk.outputs,
        budget.max_dwell_secs,
        live.then_some(LIVE_FPS),
    );
    let frames = if live { seconds * LIVE_FPS } else { *seconds };
    let at = |i: u32| -> f64 {
        match pace {
            Pace::Live => i as f64 / LIVE_FPS as f64,
            // The golden ratio spreads the moments within a second evenly.
            Pace::Sparse if hack.feedback.is_none() => {
                i as f64 + (i as f64 * 0.618_033_988_75).fract()
            }
            Pace::Sparse => i as f64,
        }
    };
    let dt = if live { 1.0 / LIVE_FPS as f32 } else { 1.0 };
    for i in 0..frames {
        let t = at(i);
        let frame = Frame {
            hack,
            t: start + t as f32,
            // The saver's care clock is the time of day.
            phase: *start as f64 * 61.0 + t,
            dt: if i == 0 { dt } else { (t - at(i - 1)) as f32 },
            seed: *seed,
        };
        let mut enc = device.create_command_encoder(&Default::default());
        renderer.draw_canvas(&mut enc, &frame)?;
        // A live run starts as one on the panel does, out of black.
        let fade = if live { (t as f32 / crate::FADE).min(1.0) } else { 1.0 };
        renderer.draw_output(&mut enc, 0, &view, format, &place, fade)?;
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(size[1]),
                },
            },
            extent,
        );
        gpu.queue.submit(Some(enc.finish()));
        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("mapping the wear readback"));
        device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .context("waiting for the GPU")?;
        {
            let bytes = readback.get_mapped_range(..).context("reading back the frame")?;
            meter.frame(&bytes, stride as usize);
        }
        readback.unmap();
        if !live || (i + 1) % LIVE_FPS == 0 {
            meter.end_second();
        }
    }

    let channels = meter.heat();
    let heat: Vec<f32> = channels.iter().map(|c| c.iter().sum::<f32>() / 3.0).collect();
    let average = (heat.iter().map(|h| *h as f64).sum::<f64>() / heat.len().max(1) as f64) as f32;
    let (duty, mean_duty) = meter.duty();
    let (flashes, (flash_frame, flash_place)) = meter.flashes();
    Ok(WearReport {
        hack: hack.id,
        desk: desk.name.clone(),
        pace: *pace,
        seconds: *seconds,
        size,
        average,
        frame_average: meter.frame_average,
        max_dwell_secs: meter.max_dwell_secs,
        hot_spot: heat.iter().copied().fold(0.0, f32::max),
        uneven: channels.iter().flatten().copied().fold(0.0, f32::max) - average,
        duty,
        mean_duty,
        share: meter.share(),
        peak: meter.peak(),
        flashes,
        flash_at: (start + at(flash_frame) as f32, flash_place),
        jump: if live { meter.jump } else { 0.0 },
        jump_at: start + at(meter.jump_at) as f32,
        heat,
    })
}

#[cfg(test)]
mod tests;
