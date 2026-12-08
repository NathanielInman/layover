//! The drawer's side of the thumbnail cache: textures for each hack's
//! pictures, decoded off the main thread, kept until `layover thumbs` draws
//! that hack again, and the loop that plays under the pointer.

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use layover_core::paths;
use layover_core::thumbs::{Shot, ThumbIndex};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Loops kept decoded: each is megabytes, and only the one under the pointer
/// plays.
const LOOPS: usize = 6;

type Frames = Rc<Vec<gdk::Texture>>;

#[derive(Default)]
pub struct Store {
    dir: PathBuf,
    index: RefCell<Option<ThumbIndex>>,
    stills: RefCell<HashMap<(String, u8), Slot<gdk::Texture>>>,
    loops: RefCell<HashMap<String, Slot<Frames>>>,
    /// The loops decoded, oldest first.
    played: RefCell<Vec<String>>,
    /// Bumped when a hack is drawn again: a decode that started before is
    /// thrown away.
    version: RefCell<HashMap<String, u32>>,
    views: RefCell<HashMap<String, Vec<Weak<View>>>>,
}

enum Slot<T> {
    Loading,
    /// Decoded, or not there.
    Ready(Option<T>),
}

/// A picture on screen, updated in place when its hack is drawn.
struct View {
    pic: glib::WeakRef<gtk::Picture>,
    id: String,
    shot: Shot,
    /// How wide it is shown, which gives its height.
    width: f64,
    /// The loop should be playing: the pointer is here, or it always plays.
    playing: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Drop for View {
    fn drop(&mut self) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.remove();
        }
    }
}

fn shot_code(s: Shot) -> u8 {
    match s {
        Shot::Early => 0,
        Shot::Still => 1,
        Shot::Loop => 2,
    }
}

impl Store {
    pub fn new() -> Rc<Store> {
        let dir = paths::thumbs_dir();
        let index = RefCell::new(ThumbIndex::load(&dir));
        Rc::new(Store { dir, index, ..Default::default() })
    }

    /// Reads the index again and loads the pictures of the hacks that were
    /// drawn since, leaving every other texture alone. When the desktop's
    /// shape changed, the pictures on screen take it.
    pub fn refresh(self: &Rc<Self>) {
        // Mid-write or gone: keep what is there.
        let Some(new) = ThumbIndex::load(&self.dir) else { return };
        let shape = self.aspect();
        let old = self.index.replace(Some(new.clone()));
        for id in changed(old.as_ref(), &new) {
            self.redrawn(&id);
        }
        if (self.aspect() - shape).abs() > 1e-6 {
            let views = self.views.borrow();
            for v in views.values().flatten().filter_map(Weak::upgrade) {
                if let Some(pic) = v.pic.upgrade() {
                    pic.set_height_request(self.height(v.width));
                }
            }
        }
    }

    /// `id` has new pictures.
    fn redrawn(self: &Rc<Self>, id: &str) {
        *self.version.borrow_mut().entry(id.into()).or_default() += 1;
        self.stills.borrow_mut().retain(|(h, _), _| h != id);
        self.loops.borrow_mut().remove(id);
        self.played.borrow_mut().retain(|h| h != id);
        for v in self.views_of(id) {
            self.fill(&v);
            if v.playing.get() {
                stop_timer(&v);
                self.play(&v);
            }
        }
    }

    fn views_of(&self, id: &str) -> Vec<Rc<View>> {
        let mut views = self.views.borrow_mut();
        let Some(list) = views.get_mut(id) else { return Vec::new() };
        list.retain(|v| v.strong_count() > 0);
        list.iter().filter_map(Weak::upgrade).collect()
    }

    /// Height over width of the pictures (the desktop's shape).
    fn aspect(&self) -> f64 {
        self.index
            .borrow()
            .as_ref()
            .filter(|i| i.size[0] > 0)
            .map(|i| i.size[1] as f64 / i.size[0] as f64)
            .unwrap_or(9.0 / 32.0)
    }

    fn height(&self, width: f64) -> i32 {
        (width * self.aspect()).round() as i32
    }

    fn fps(&self) -> u32 {
        self.index.borrow().as_ref().map(|i| i.loop_fps).filter(|f| *f > 0).unwrap_or(8)
    }

    fn version_of(&self, id: &str) -> u32 {
        self.version.borrow().get(id).copied().unwrap_or(0)
    }

    fn indexed(&self, id: &str) -> bool {
        self.index.borrow().as_ref().is_some_and(|i| i.hacks.contains_key(id))
    }

    /// Whether any of `ids` has no pictures yet.
    pub fn missing(&self, ids: &[&str]) -> bool {
        ids.iter().any(|id| !self.indexed(id))
    }

    /// Puts the view's picture in, now or once it is decoded. The old one
    /// stays until then.
    fn fill(self: &Rc<Self>, view: &Rc<View>) {
        let key = (view.id.clone(), shot_code(view.shot));
        match self.stills.borrow().get(&key) {
            Some(Slot::Ready(t)) => return show(view, t.as_ref()),
            Some(Slot::Loading) => return,
            None => {}
        }
        if !self.indexed(&view.id) {
            return show(view, None);
        }
        self.stills.borrow_mut().insert(key.clone(), Slot::Loading);
        let path = ThumbIndex::file(&self.dir, &view.id, view.shot);
        let (store, version) = (self.clone(), self.version_of(&view.id));
        glib::spawn_future_local(async move {
            let texture = decode(path).await;
            if store.version_of(&key.0) != version {
                return;
            }
            store.stills.borrow_mut().insert(key.clone(), Slot::Ready(texture.clone()));
            for v in store.views_of(&key.0) {
                if shot_code(v.shot) == key.1 && !v.playing.get() {
                    show(&v, texture.as_ref());
                }
            }
        });
    }

    /// Starts the view's loop, now or once its frames are cut.
    fn play(self: &Rc<Self>, view: &Rc<View>) {
        match self.loops.borrow().get(&view.id) {
            Some(Slot::Ready(Some(f))) => return start_timer(view, f.clone(), self.fps()),
            Some(_) => return,
            None => {}
        }
        if !self.indexed(&view.id) {
            return;
        }
        let Some(n) = self.index.borrow().as_ref().map(|i| i.loop_frames.max(1) as usize) else {
            return;
        };
        let id = view.id.clone();
        self.loops.borrow_mut().insert(id.clone(), Slot::Loading);
        let path = ThumbIndex::file(&self.dir, &id, Shot::Loop);
        let (store, version) = (self.clone(), self.version_of(&id));
        glib::spawn_future_local(async move {
            let frames = gio::spawn_blocking(move || cut(&path, n)).await.ok().flatten();
            if store.version_of(&id) != version {
                return;
            }
            let frames = frames.map(Rc::new);
            store.keep_loop(&id, frames.clone());
            let Some(frames) = frames else { return };
            for v in store.views_of(&id) {
                if v.playing.get() {
                    start_timer(&v, frames.clone(), store.fps());
                }
            }
        });
    }

    fn keep_loop(&self, id: &str, frames: Option<Frames>) {
        let mut loops = self.loops.borrow_mut();
        let mut played = self.played.borrow_mut();
        loops.insert(id.into(), Slot::Ready(frames));
        played.retain(|h| h != id);
        played.push(id.into());
        while played.len() > LOOPS {
            loops.remove(&played.remove(0));
        }
    }
}

/// The hacks whose pictures in `new` are not the ones `old` knew.
fn changed(old: Option<&ThumbIndex>, new: &ThumbIndex) -> Vec<String> {
    new.hacks
        .iter()
        .filter(|(id, key)| old.and_then(|o| o.hacks.get(*id)) != Some(*key))
        .map(|(id, _)| id.clone())
        .collect()
}

/// A PNG as a texture, decoded off the main thread.
pub async fn decode(path: PathBuf) -> Option<gdk::Texture> {
    gio::spawn_blocking(move || gdk::Texture::from_filename(path).ok()).await.ok().flatten()
}

/// A loop's frames, cut from its strip. The strip says how big they are: the
/// index may already be at another desktop's size.
fn cut(path: &Path, n: usize) -> Option<Vec<gdk::Texture>> {
    let strip = gdk::Texture::from_filename(path).ok()?;
    let (w, h) = (strip.width() as usize, strip.height() as usize / n);
    if w == 0 || h == 0 || h * n != strip.height() as usize {
        return None;
    }
    let stride = w * 4;
    let mut bytes = vec![0u8; stride * h * n];
    strip.download(&mut bytes, stride);
    let bytes = glib::Bytes::from_owned(bytes);
    let frame = stride * h;
    let frames = (0..n)
        .map(|i| {
            gdk::MemoryTexture::new(
                w as i32,
                h as i32,
                gdk::MemoryFormat::B8g8r8a8Premultiplied,
                &glib::Bytes::from_bytes(&bytes, i * frame..(i + 1) * frame),
                stride,
            )
            .upcast::<gdk::Texture>()
        })
        .collect();
    Some(frames)
}

fn show(view: &View, texture: Option<&gdk::Texture>) {
    let Some(pic) = view.pic.upgrade() else { return };
    match texture {
        Some(t) => {
            pic.set_paintable(Some(t));
            pic.remove_css_class("missing");
        }
        None if pic.paintable().is_none() => pic.add_css_class("missing"),
        None => {}
    }
}

fn start_timer(view: &Rc<View>, frames: Frames, fps: u32) {
    if view.timer.borrow().is_some() || frames.is_empty() {
        return;
    }
    let at = Cell::new(0usize);
    let weak = Rc::downgrade(view);
    let tick = move || {
        let Some(pic) = weak.upgrade().and_then(|v| v.pic.upgrade()) else { return };
        pic.set_paintable(Some(&frames[at.get() % frames.len()]));
        pic.remove_css_class("missing");
        at.set(at.get() + 1);
    };
    tick();
    let id = glib::timeout_add_local(Duration::from_millis(1000 / fps as u64), move || {
        tick();
        glib::ControlFlow::Continue
    });
    *view.timer.borrow_mut() = Some(id);
}

fn stop_timer(view: &View) {
    if let Some(id) = view.timer.borrow_mut().take() {
        id.remove();
    }
}

/// What makes a picture play its loop.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Plays {
    Never,
    /// While the pointer is over it.
    Hovered,
    Always,
}

/// A picture of `id`, shown `width` wide, that keeps up with `layover thumbs`.
pub fn picture(store: &Rc<Store>, id: &str, shot: Shot, width: f64, plays: Plays) -> gtk::Picture {
    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Cover);
    pic.set_can_shrink(true);
    pic.set_size_request(-1, store.height(width));
    pic.add_css_class("thumb");
    let view = Rc::new(View {
        pic: pic.downgrade(),
        id: id.into(),
        shot,
        width,
        playing: Cell::new(false),
        timer: RefCell::default(),
    });
    store.views.borrow_mut().entry(id.into()).or_default().push(Rc::downgrade(&view));
    store.fill(&view);
    let start = {
        let (store, view) = (store.clone(), view.clone());
        move || {
            view.playing.set(true);
            store.play(&view);
        }
    };
    let stop = {
        let (store, view) = (store.clone(), view.clone());
        move || {
            view.playing.set(false);
            stop_timer(&view);
            store.fill(&view);
        }
    };
    match plays {
        Plays::Never => {
            // The picture owns its view.
            pic.connect_destroy(move |_| drop(view.clone()));
        }
        Plays::Always => {
            pic.connect_map(move |_| start());
            pic.connect_unmap(move |_| stop());
        }
        Plays::Hovered => {
            let motion = gtk::EventControllerMotion::new();
            motion.connect_enter(move |_, _, _| start());
            let s = stop.clone();
            motion.connect_leave(move |_| s());
            pic.add_controller(motion);
            pic.connect_unmap(move |_| stop());
        }
    }
    pic
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_redrawn_hacks_are_loaded_again() {
        let index = |keys: &[(&str, &str)]| ThumbIndex {
            hacks: keys.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            ..Default::default()
        };
        let old = index(&[("a", "1"), ("b", "1"), ("c", "1")]);
        let new = index(&[("a", "1"), ("b", "2"), ("d", "1")]);
        assert_eq!(changed(Some(&old), &new), ["b", "d"]);
        assert_eq!(changed(None, &old), ["a", "b", "c"]);
        assert!(changed(Some(&old), &old).is_empty());
    }
}
