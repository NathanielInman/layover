//! Tier I: pictures for the image hacks, from `[saver] images` or
//! `[saver.immich]` and nothing else. Layover never captures the desktop
//! (`ext-image-copy-capture`, `wlr-screencopy`): a grab would show open
//! windows to anyone walking past.
//!
//! The [`Deck`] hands the renderer one picture at a time, already decoded,
//! turned upright (EXIF), stretched to a square `edge × edge` layer with its
//! mip chain, and with its real aspect beside it so the shader can fit it.
//! A folder or Immich deck decodes on a thread one picture ahead; the test
//! cards (the wear test, thumbnails, and a picture hack asked for by name
//! when neither source is set) are generated on the spot from a fixed seed,
//! so they are deterministic. A source that is set but can't be read shows
//! nothing.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The most pictures a hack can keep on the GPU at once.
pub const MAX_SLOTS: u32 = 16;

/// The file types a picture folder is searched for.
pub const EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// How many test cards there are before they repeat.
pub const CARDS: u32 = 6;

/// Changes when the test cards do, so cached thumbnails of picture hacks
/// are drawn again.
pub const CARD_KEY: &str = "test-cards-1";

/// Stop searching after this many pictures or this many folders deep.
pub(crate) const MAX_FILES: usize = 100_000;
const MAX_DEPTH: usize = 8;

/// One decoded picture: square `edge × edge` RGBA layers, full size first
/// and halved down to 1 × 1, and the aspect (width / height) it really has.
#[derive(Clone, Debug)]
pub struct Picture {
    pub aspect: f32,
    pub edge: u32,
    pub levels: Vec<Vec<u8>>,
}

impl Picture {
    /// Build the mip chain under a full-size `edge × edge` RGBA layer.
    fn from_rgba(aspect: f32, edge: u32, rgba: Vec<u8>) -> Picture {
        let mut levels = vec![rgba];
        let mut e = edge;
        while e > 1 {
            let half = e / 2;
            let src = levels.last().expect("a level");
            let mut out = vec![0u8; (half * half * 4) as usize];
            for y in 0..half as usize {
                for x in 0..half as usize {
                    for c in 0..4 {
                        let at = |xx: usize, yy: usize| src[(yy * e as usize + xx) * 4 + c] as u32;
                        let sum = at(2 * x, 2 * y)
                            + at(2 * x + 1, 2 * y)
                            + at(2 * x, 2 * y + 1)
                            + at(2 * x + 1, 2 * y + 1);
                        out[(y * half as usize + x) * 4 + c] = ((sum + 2) / 4) as u8;
                    }
                }
            }
            levels.push(out);
            e = half;
        }
        Picture { aspect, edge, levels }
    }
}

/// Whether `path` names a picture by its extension.
pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Walk `dir` and its subfolders, calling `found` for each picture until it
/// returns false. Hidden files and folders are skipped.
fn walk(dir: &Path, depth: usize, found: &mut dyn FnMut(PathBuf) -> bool) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return true };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = e.path();
        // Follow a symlinked picture, never a symlinked folder (no loops).
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if depth < MAX_DEPTH && !walk(&path, depth + 1, found) {
                return false;
            }
        } else if is_picture(&path)
            && (ft.is_file() || (ft.is_symlink() && path.is_file()))
            && !found(path)
        {
            return false;
        }
    }
    true
}

/// Every picture under `dir`, sorted, up to a limit.
pub fn scan(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(dir, 0, &mut |p| {
        out.push(p);
        out.len() < MAX_FILES
    });
    out
}

/// Whether the configured picture source (`[saver.immich]` or `[saver] images`)
/// has at least one picture. This reads the folder or queries Immich, so a
/// share or network can make it slow: the daemon calls it from a thread of its own.
pub fn available(saver: &layover_core::config::Saver) -> bool {
    if saver.immich.is_configured() {
        return crate::immich::has_any(&saver.immich);
    }
    let Some(dir) = saver.images_dir() else { return false };
    let mut any = false;
    walk(&dir, 0, &mut |_| {
        any = true;
        false
    });
    any
}

fn decode_reader<R: std::io::BufRead + std::io::Seek>(
    reader: image::ImageReader<R>,
    label: &str,
    edge: u32,
) -> Result<Picture> {
    let mut decoder = reader.with_guessed_format()?.into_decoder()?;
    let orientation = image::ImageDecoder::orientation(&mut decoder)?;
    let mut img = image::DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        bail!("{label} is empty");
    }
    let mut rgba = img.thumbnail_exact(edge, edge).to_rgba8().into_raw();
    // Transparent parts sit on black.
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        for c in &mut px[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
        px[3] = 255;
    }
    Ok(Picture::from_rgba(w as f32 / h as f32, edge, rgba))
}

/// Decode the picture at `path` into an `edge × edge` layer.
pub fn decode(path: &Path, edge: u32) -> Result<Picture> {
    let reader =
        image::ImageReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    decode_reader(reader, &path.display().to_string(), edge)
}

/// Decode an encoded picture in memory into an `edge × edge` layer.
pub(crate) fn decode_bytes(bytes: &[u8], edge: u32) -> Result<Picture> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    decode_reader(reader, "picture", edge)
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// Smooth value noise in 0..1 on a lattice of `seed`.
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (x - xi, y - yi);
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let at = |i: f32, j: f32| {
        let h = hash(
            (i as i32 as u32).wrapping_mul(73_856_093)
                ^ (j as i32 as u32).wrapping_mul(19_349_663)
                ^ seed.wrapping_mul(83_492_791),
        );
        h as f32 / u32::MAX as f32
    };
    let a = at(xi, yi);
    let b = at(xi + 1.0, yi);
    let c = at(xi, yi + 1.0);
    let d = at(xi + 1.0, yi + 1.0);
    a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy
}

fn fbm(x: f32, y: f32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut f) = (0.0, 0.5, 1.0);
    for o in 0..4 {
        sum += amp * noise(x * f, y * f, seed + o);
        amp *= 0.5;
        f *= 2.03;
    }
    sum
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// A test card's look: aspect, sky top, sky at the horizon, near ridge, sun.
type Look = (f32, [f32; 3], [f32; 3], [f32; 3], [f32; 3]);

/// Test card `n`: a made-up photograph (sky, a sun, three ridges of hills
/// with texture, and a bright lake) drawn from a fixed seed. Each card has
/// its own palette and shape (portrait and square ones among them, a dusk and
/// a night), and the daylight ones are as bright as a photo, so the wear
/// test measures picture hacks against something honest.
pub fn test_card(n: u32, edge: u32) -> Picture {
    let n = n % CARDS;
    const LOOKS: [Look; CARDS as usize] = [
        (1.5, [0.32, 0.52, 0.86], [0.92, 0.90, 0.84], [0.16, 0.30, 0.14], [1.0, 0.97, 0.88]),
        (4.0 / 3.0, [0.30, 0.18, 0.42], [0.98, 0.62, 0.34], [0.12, 0.08, 0.12], [1.0, 0.86, 0.60]),
        (2.0 / 3.0, [0.58, 0.70, 0.86], [0.96, 0.97, 0.98], [0.82, 0.86, 0.92], [1.0, 1.0, 0.96]),
        (
            16.0 / 9.0,
            [0.10, 0.36, 0.52],
            [0.66, 0.84, 0.86],
            [0.08, 0.26, 0.30],
            [0.98, 0.98, 0.90],
        ),
        (1.0, [0.62, 0.46, 0.30], [0.96, 0.84, 0.62], [0.36, 0.20, 0.10], [1.0, 0.94, 0.78]),
        (0.8, [0.06, 0.08, 0.20], [0.36, 0.40, 0.58], [0.04, 0.05, 0.08], [0.92, 0.94, 1.0]),
    ];
    let (aspect, top, horizon, near, sun) = LOOKS[n as usize];
    let seed = 101 + n * 7;
    let sun_at = [aspect * (0.25 + 0.5 * (hash(seed) % 100) as f32 / 100.0), 0.68];
    let mut rgba = Vec::with_capacity((edge * edge * 4) as usize);
    for j in 0..edge {
        // Row 0 is the top of the picture.
        let y = 1.0 - (j as f32 + 0.5) / edge as f32;
        for i in 0..edge {
            let x = (i as f32 + 0.5) / edge as f32 * aspect;
            let mut c = mix3(horizon, top, ((y - 0.45) / 0.55).powf(0.8));
            let cloud = fbm(x * 3.0, y * 6.0, seed) - 0.45;
            c = mix3(c, [0.95, 0.95, 0.95], cloud * 1.6 * (y - 0.45).max(0.0) * 2.0);
            let d = ((x - sun_at[0]).powi(2) + (y - sun_at[1]).powi(2)).sqrt();
            c = mix3(c, sun, 1.0 - ((d - 0.05) / 0.012).clamp(0.0, 1.0));
            c = mix3(c, sun, 0.35 * (-d * 9.0).exp());
            // Three ridges, far to near, each darker and more textured.
            for (k, (base, height)) in [(0.50, 0.10), (0.40, 0.12), (0.26, 0.10)].iter().enumerate()
            {
                let k = k as u32;
                let ridge = base + height * fbm(x * (1.5 + k as f32), 0.0, seed + 10 + k);
                if y < ridge {
                    let far = 1.0 - (k as f32 + 1.0) / 3.0;
                    let ground = mix3(near, horizon, far * 0.7);
                    let grain = fbm(x * 40.0, y * 40.0, seed + 20 + k);
                    c = [0, 1, 2].map(|q| ground[q] * (0.7 + 0.6 * grain));
                }
            }
            // A lake in front that mirrors the sky.
            if y < 0.14 {
                let ripple = noise(x * 60.0, y * 300.0, seed + 30);
                let sky = mix3(horizon, top, 0.3);
                c = mix3(sky, [1.0, 1.0, 1.0], ripple * 0.35);
            }
            for v in c {
                rgba.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            rgba.push(255);
        }
    }
    Picture::from_rgba(aspect, edge, rgba)
}

/// How long after a folder had nothing to show before it is tried again.
const RETRY: Duration =
    if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(15) };

/// Files that won't open in a row before the folder counts as gone (a share
/// that dropped fails every one of them).
const MAX_TRIES: usize = 20;

/// The picture at this place in the shuffled order, at this edge.
struct Ask {
    seq: usize,
    edge: u32,
}

enum Got {
    /// How many pictures the folder has.
    Count(usize),
    /// A picture, and the place to ask for next (decode failures skipped).
    Loaded { next: usize, pic: Picture },
    /// The folder is missing, empty or out of reach.
    Nothing,
}

/// Pictures for the renderer, one at a time.
pub struct Deck {
    kind: Kind,
    /// The next place in the order to hand out.
    seq: usize,
    /// How many different pictures there are (0 until a folder is searched).
    count: usize,
    ready: Option<Picture>,
}

enum Kind {
    Cards(HashMap<(u32, u32), Picture>),
    Async {
        ask: mpsc::Sender<Ask>,
        got: mpsc::Receiver<Got>,
        asked: Option<u32>,
        retry_at: Option<Instant>,
    },
}

impl Default for Deck {
    fn default() -> Self {
        Deck::cards()
    }
}

impl Deck {
    /// The test cards, in order.
    pub fn cards() -> Deck {
        Deck { kind: Kind::Cards(HashMap::new()), seq: 0, count: CARDS as usize, ready: None }
    }

    /// Build a deck from `[saver]` (`[saver.immich]` or `[saver] images`), or
    /// `None` when neither source is configured.
    pub fn from_saver(saver: &layover_core::config::Saver, seed: f32) -> Option<Deck> {
        if saver.immich.is_configured() {
            Some(Deck::immich(saver.immich.clone(), seed))
        } else {
            saver.images_dir().map(|dir| Deck::folder(dir, seed))
        }
    }

    /// The pictures under `dir` in an order shuffled by `seed`. The folder
    /// is searched and its files read on a thread of their own, one picture
    /// ahead, so a slow share never holds up a frame. A folder that is
    /// missing, empty or out of reach gives no pictures and is searched
    /// again every [`RETRY`].
    pub fn folder(dir: PathBuf, seed: f32) -> Deck {
        let (ask_tx, ask_rx) = mpsc::channel::<Ask>();
        let (got_tx, got_rx) = mpsc::channel::<Got>();
        std::thread::Builder::new()
            .name("layover-pictures".into())
            .spawn(move || serve(&dir, seed, &ask_rx, &got_tx))
            .ok();
        Deck {
            kind: Kind::Async { ask: ask_tx, got: got_rx, asked: None, retry_at: None },
            seq: 0,
            count: 0,
            ready: None,
        }
    }

    /// Matching pictures from an Immich server in an order shuffled by
    /// `seed`, fetched one picture ahead on a thread of its own.
    pub fn immich(cfg: layover_core::config::Immich, seed: f32) -> Deck {
        let (ask_tx, ask_rx) = mpsc::channel::<Ask>();
        let (got_tx, got_rx) = mpsc::channel::<Got>();
        std::thread::Builder::new()
            .name("layover-immich".into())
            .spawn(move || serve_immich(&cfg, seed, &ask_rx, &got_tx))
            .ok();
        Deck {
            kind: Kind::Async { ask: ask_tx, got: got_rx, asked: None, retry_at: None },
            seq: 0,
            count: 0,
            ready: None,
        }
    }

    /// How many different pictures the deck has (0 until the source is searched).
    pub fn count(&self) -> usize {
        self.count
    }

    /// Whether the next picture at `edge` is ready to take. Asks for it when
    /// it isn't.
    pub fn has(&mut self, edge: u32) -> bool {
        self.want(edge);
        matches!(self.kind, Kind::Cards(_)) || self.ready.is_some()
    }

    /// The next picture at `edge`, when it is ready. Asks for the one after.
    pub fn take(&mut self, edge: u32) -> Option<Picture> {
        self.poll();
        if let Kind::Cards(cache) = &mut self.kind {
            let n = (self.seq % CARDS as usize) as u32;
            self.seq += 1;
            return Some(cache.entry((n, edge)).or_insert_with(|| test_card(n, edge)).clone());
        }
        let pic = self.ready.take_if(|p| p.edge == edge);
        self.want(edge);
        pic
    }

    /// Start decoding the next picture at `edge` if nothing is on the way.
    pub fn want(&mut self, edge: u32) {
        self.poll();
        if let Kind::Async { ask, asked, retry_at, .. } = &mut self.kind {
            // A picture decoded for another hack's edge is decoded again.
            if self.ready.as_ref().is_some_and(|p| p.edge != edge) {
                self.ready = None;
            }
            if self.ready.is_none()
                && asked.is_none()
                && retry_at.is_none_or(|at| Instant::now() >= at)
                && ask.send(Ask { seq: self.seq, edge }).is_ok()
            {
                *asked = Some(edge);
            }
        }
    }

    fn poll(&mut self) {
        let Kind::Async { got, asked, retry_at, .. } = &mut self.kind else { return };
        while let Ok(msg) = got.try_recv() {
            match msg {
                Got::Count(n) => self.count = n,
                Got::Loaded { next, pic } => {
                    *asked = None;
                    *retry_at = None;
                    self.seq = next;
                    self.ready = Some(pic);
                }
                Got::Nothing => {
                    *asked = None;
                    *retry_at = Some(Instant::now() + RETRY);
                }
            }
        }
    }
}

/// The folder deck's thread: search the folder when first asked (and again
/// when it had nothing), then decode what is asked for.
fn serve(dir: &Path, seed: f32, asks: &mpsc::Receiver<Ask>, out: &mpsc::Sender<Got>) {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut said = false;
    while let Ok(Ask { seq, edge }) = asks.recv() {
        if paths.is_empty() {
            paths = scan(dir);
            shuffle(&mut paths, seed);
            if out.send(Got::Count(paths.len())).is_err() {
                return;
            }
        }
        let mut answer = Got::Nothing;
        for at in seq..seq + paths.len().min(MAX_TRIES) {
            match decode(&paths[at % paths.len()], edge) {
                Ok(pic) => {
                    answer = Got::Loaded { next: at + 1, pic };
                    break;
                }
                // The error names the file; only say that one was skipped.
                Err(_) => eprintln!("layover: skipping a picture that won't open"),
            }
        }
        match &answer {
            Got::Nothing => {
                if !said {
                    eprintln!("layover: no pictures to show from {}", dir.display());
                }
                said = true;
                paths.clear();
            }
            _ => said = false,
        }
        if out.send(answer).is_err() {
            return;
        }
    }
}

/// The Immich deck's thread: resolve filters and query matching asset IDs
/// when first asked (and again after an outage), then fetch and decode one
/// preview ahead.
fn serve_immich(
    cfg: &layover_core::config::Immich,
    seed: f32,
    asks: &mpsc::Receiver<Ask>,
    out: &mpsc::Sender<Got>,
) {
    let mut session: Option<crate::immich::Session> = None;
    let mut said = false;
    while let Ok(Ask { seq, edge }) = asks.recv() {
        if session.is_none() {
            match crate::immich::session(cfg) {
                Ok(mut s) => {
                    shuffle(&mut s.ids, seed);
                    if out.send(Got::Count(s.ids.len())).is_err() {
                        return;
                    }
                    if !s.ids.is_empty() {
                        session = Some(s);
                    }
                }
                Err(e) => {
                    if !said {
                        eprintln!("layover: immich unavailable ({e:#})");
                    }
                    said = true;
                    if out.send(Got::Nothing).is_err() {
                        return;
                    }
                    continue;
                }
            }
        }
        let mut answer = Got::Nothing;
        if let Some(s) = session.as_ref() {
            for at in seq..seq + s.ids.len().min(MAX_TRIES) {
                match crate::immich::fetch_picture(s, &s.ids[at % s.ids.len()], edge) {
                    Ok(pic) => {
                        answer = Got::Loaded { next: at + 1, pic };
                        break;
                    }
                    // Keep asset IDs and filenames out of the log.
                    Err(_) => eprintln!("layover: skipping a picture that won't load"),
                }
            }
        }
        match &answer {
            Got::Nothing => {
                if !said {
                    eprintln!("layover: no pictures to show from immich");
                }
                said = true;
                session = None;
            }
            _ => said = false,
        }
        if out.send(answer).is_err() {
            return;
        }
    }
}

/// Fisher-Yates from a fixed seed: each run its own order.
fn shuffle<T>(items: &mut [T], seed: f32) {
    let mut state = hash((seed.fract() * 1e7) as u32 ^ 0x9e37_79b9) | 1;
    for i in (1..items.len()).rev() {
        state = hash(state.wrapping_add(i as u32));
        items.swap(i, state as usize % (i + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("layover-pictures-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([(x * 255 / w) as u8, (y * 255 / h) as u8, 90, 255])
        });
        img.save(path).unwrap();
    }

    #[test]
    fn test_cards_are_deterministic_and_carry_their_aspect() {
        let a = test_card(2, 64);
        let b = test_card(2, 64);
        assert_eq!(a.levels, b.levels);
        assert!(a.aspect < 1.0, "card 2 is portrait");
        assert_eq!(a.levels.len(), 7, "64 down to 1");
        assert_eq!(a.levels.last().unwrap().len(), 4);
        let mean: f32 = a.levels[0]
            .chunks(4)
            .map(|p| (p[0] as f32 + p[1] as f32 + p[2] as f32) / 765.0)
            .sum::<f32>()
            / (64.0 * 64.0);
        assert!(mean > 0.3, "a daylight card is bright: {mean}");
    }

    #[test]
    fn a_folder_is_searched_with_its_subfolders_and_hidden_files_skipped() {
        let dir = tmp("scan");
        std::fs::create_dir_all(dir.join("trip/day2")).unwrap();
        std::fs::create_dir_all(dir.join(".thumbs")).unwrap();
        write_png(&dir.join("a.png"), 4, 2);
        write_png(&dir.join("trip/day2/b.PNG"), 2, 4);
        write_png(&dir.join(".thumbs/c.png"), 2, 2);
        std::fs::write(dir.join("notes.txt"), "not a picture").unwrap();
        let found = scan(&dir);
        assert_eq!(found, vec![dir.join("a.png"), dir.join("trip/day2/b.PNG")]);
        let saver = |images: &str| layover_core::config::Saver {
            images: images.into(),
            ..Default::default()
        };
        assert!(available(&saver(dir.to_str().unwrap())));
        assert!(!available(&saver("")));
        assert!(!available(&saver(dir.join("trip/nowhere").to_str().unwrap())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_decoded_picture_is_square_with_its_real_aspect() {
        let dir = tmp("decode");
        write_png(&dir.join("wide.png"), 40, 10);
        let pic = decode(&dir.join("wide.png"), 32).unwrap();
        assert_eq!((pic.edge, pic.aspect), (32, 4.0));
        assert_eq!(pic.levels[0].len(), 32 * 32 * 4);
        assert!(decode(&dir.join("missing.png"), 32).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Take from `deck` until a picture comes or the time is up.
    fn wait_for(deck: &mut Deck, millis: u64) -> Option<Picture> {
        let end = Instant::now() + Duration::from_millis(millis);
        while Instant::now() < end {
            if let Some(p) = deck.take(16) {
                return Some(p);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn a_folder_deck_skips_files_that_wont_open() {
        let dir = tmp("deck");
        std::fs::write(dir.join("broken.jpg"), "not a jpeg").unwrap();
        write_png(&dir.join("good.png"), 8, 8);
        let mut deck = Deck::folder(dir.clone(), 0.5);
        for _ in 0..3 {
            let p = wait_for(&mut deck, 20_000).expect("the good picture comes round again");
            assert!(p.aspect == 1.0 && p.edge == 16);
        }
        assert_eq!(deck.count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A share that is down never turns into test cards on the screen, and
    /// is picked up when it comes back.
    #[test]
    fn a_folder_out_of_reach_shows_nothing_until_it_is_back() {
        let dir = tmp("away");
        std::fs::remove_dir_all(&dir).unwrap();
        let mut deck = Deck::folder(dir.clone(), 0.5);
        assert!(wait_for(&mut deck, 300).is_none());
        assert!(!deck.has(16));
        std::fs::create_dir_all(&dir).unwrap();
        write_png(&dir.join("back.png"), 8, 4);
        assert_eq!(wait_for(&mut deck, 20_000).expect("it is back").aspect, 2.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Once round the folder shows every picture once, whatever the seed.
    #[test]
    fn a_round_of_the_folder_shows_every_picture_once() {
        let dir = tmp("round");
        for w in 1..=6 {
            write_png(&dir.join(format!("{w}.png")), w * 8, 8);
        }
        let mut deck = Deck::folder(dir.clone(), 0.31);
        let mut seen: Vec<u32> =
            (0..6).map(|_| wait_for(&mut deck, 20_000).unwrap().aspect as u32).collect();
        seen.sort_unstable();
        assert_eq!(seen, [1, 2, 3, 4, 5, 6]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shuffles_are_stable_per_seed() {
        let mut a: Vec<u32> = (0..20).collect();
        let mut b = a.clone();
        shuffle(&mut a, 0.25);
        shuffle(&mut b, 0.25);
        assert_eq!(a, b);
        let mut c: Vec<u32> = (0..20).collect();
        shuffle(&mut c, 0.75);
        assert_ne!(a, c);
        let mut sorted = a.clone();
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
    }
}
