//! The drawer: the idle line now (state, why, the rail, Start and Hold),
//! the hacks with their wear numbers and a preview each, and the history
//! of what the line did and why.

use crate::job::{Job, Outcome, Pace};
use crate::linux::{NOT_RUNNING, load_config};
use crate::thumbs::Plays;
use bar_anchor::Anchor;
use bar_anchor::motion::{Motion, Spring};
use bar_anchor::outside::Outside;
use bar_anchor::stage::Stage;
use bar_anchor::widgets::{Status, set_status};
use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge as LsEdge, Layer, LayerShell};
use layover_core::board::{BoardEvent, Snapshot};
use layover_core::config::Config;
use layover_core::lamp::{Lamp, MOON};
use layover_core::paths;
use layover_core::protocol::Request;
use layover_core::thumbs::Shot;
use layover_core::wear_cache::WearCache;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

pub enum Msg {
    /// Another app's drawer opened: close this one.
    OtherDrawerOpened,
    Event(BoardEvent),
    /// The config or the wear cache changed.
    Reload,
    /// The daemon's socket closed.
    Disconnected,
    /// A line of `layover wear`'s output.
    MeasureLine(String),
    /// `layover wear` ended.
    Measured(Outcome),
    /// A line for the notice: the text and whether it is an error.
    Notice(String, bool),
    /// `layover thumbs` wrote its index: load the new pictures.
    ThumbsChanged,
    /// `layover thumbs` ended.
    ThumbsDone(Outcome),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Now,
    Hacks,
    History,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Now, Tab::Hacks, Tab::History];
    fn label(self) -> &'static str {
        match self {
            Tab::Now => "Now",
            Tab::Hacks => "Hacks",
            Tab::History => "History",
        }
    }
}

/// What a quick menu item does.
type MenuAction = Box<dyn Fn(&Rc<Drawer>)>;

/// The quick menu's width.
const MENU_WIDTH: f64 = 300.0;

/// How long a notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(4);
/// How long an error stays.
const ERROR_FOR: Duration = Duration::from_secs(8);
/// Simulated minutes a hack is measured for.
const MEASURE_MINUTES: &str = "60";
/// How long `Preview` shows a hack.
const PREVIEW: &str = "20s";

pub(crate) fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    for c in classes {
        l.add_css_class(c);
    }
    l
}

pub(crate) fn wrapped(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(text, classes);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l
}

pub(crate) fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn find_monitor(name: &str) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    let list = display.monitors();
    (0..list.n_items())
        .filter_map(|i| list.item(i).and_downcast::<gdk::Monitor>())
        .find(|m| m.connector().is_some_and(|c| c == name))
}

/// `layover` next to `layover-board`, else on PATH.
pub(crate) fn layover_exe() -> std::ffi::OsString {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("layover")))
        .filter(|p| p.exists())
        .map(|p| p.into_os_string())
        .unwrap_or_else(|| "layover".into())
}

/// Names `w` for a screen reader where its text alone doesn't say enough.
pub(crate) fn name(w: &impl IsA<gtk::Accessible>, text: &str) {
    // A button with a label is named after it, over any name given.
    w.reset_relation(gtk::AccessibleRelation::LabelledBy);
    w.update_property(&[gtk::accessible::Property::Label(text)]);
}

/// A glyph that only decorates: screen readers skip it.
fn glyph(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .accessible_role(gtk::AccessibleRole::Presentation)
        .label(text)
        .xalign(0.0)
        .css_classes(classes.to_vec())
        .build()
}

/// Shows `b` as picked or not, also to a screen reader.
pub(crate) fn set_picked(b: &gtk::Button, on: bool) {
    if on {
        b.add_css_class("active");
    } else {
        b.remove_css_class("active");
    }
    b.update_state(&[gtk::accessible::State::Pressed(if on {
        gtk::AccessibleTristate::True
    } else {
        gtk::AccessibleTristate::False
    })]);
}

/// The snapshot as the drawer shows it without a daemon: nothing runs and
/// nothing holds, and what it last knew of the hacks and the day stays.
/// The color a snapshot is drawn in: the lamp's class (`armed`, `warn`,
/// `error`, `saver`, `dark` or `off`), which says how much is wrong, where
/// the state only says where the line is.
fn tone(s: &Snapshot) -> &str {
    if s.lamp.class.is_empty() { &s.state } else { &s.lamp.class }
}

/// The shared look's state for the lamp's class: amber is caution, red is
/// stop, a running saver is frost, and armed, dark and off are idle.
fn status(s: &Snapshot) -> Status {
    match tone(s) {
        "warn" | "held" => Status::Caution,
        "error" => Status::Stop,
        "saver" => Status::Frost,
        _ => Status::Idle,
    }
}

fn without_daemon(last: Option<Snapshot>) -> Snapshot {
    let last = last.unwrap_or_default();
    Snapshot {
        lamp: Lamp::off(),
        state: "off".into(),
        headline: "Not running".into(),
        reason: format!("{NOT_RUNNING} `layover daemon` starts it."),
        hacks: last.hacks,
        history: last.history,
        day: last.day,
        ..Default::default()
    }
}

/// A `layover wear` run in progress.
pub(crate) struct Measure {
    job: Job,
    /// Hacks finished, of how many.
    done: usize,
    total: usize,
}

/// Whether a line of `layover wear` finishes a hack: it prints a line per
/// run, then one that names the hack's heat map, pass or fail.
fn measured_one(line: &str) -> bool {
    line.contains("heat map ")
}

pub struct Drawer {
    pub(crate) window: gtk::ApplicationWindow,
    /// Closes the drawer on an outside press, which still lands. Only a
    /// layer surface has one.
    outside: Option<Rc<Outside>>,
    pub(crate) tx: async_channel::Sender<Msg>,
    stage: Stage,
    spring: Spring,
    visible: Cell<bool>,
    pub(crate) snap: RefCell<Option<Snapshot>>,
    pub(crate) cfg: RefCell<Config>,
    tab: Cell<Tab>,
    tabs: Vec<(Tab, gtk::Button)>,
    lamp: gtk::Label,
    sub: gtk::Label,
    chip: gtk::Label,
    notice: gtk::Label,
    pub(crate) content: gtk::Box,
    pub(crate) wear: RefCell<Option<WearCache>>,
    pub(crate) measure: RefCell<Option<Measure>>,
    /// The daemon's subscription is up.
    pub(crate) online: Cell<bool>,
    /// Weights asked for and not answered yet, by hack: the request's
    /// number and what it asks.
    pub(crate) pending: RefCell<HashMap<String, (u32, layover_core::config::Weight)>>,
    message: RefCell<Option<(String, bool)>>,
    message_timer: RefCell<Option<glib::SourceId>>,
    /// What the content was last drawn from: a render that would draw the
    /// same thing leaves it (and its scroll, focus and hover) alone.
    rendered: RefCell<String>,
    pub(crate) thumbs: Rc<crate::thumbs::Store>,
    pub(crate) thumbs_started: Cell<bool>,
    thumbs_failed: Cell<bool>,
    pub(crate) thumbs_job: RefCell<Option<Job>>,
    /// Drawing a screenshot with `--shot`: start nothing.
    pub(crate) shooting: Cell<bool>,
    pub(crate) hacks_ui: RefCell<Option<Rc<crate::hacks::HacksUi>>>,
    pub(crate) sheet_ui: RefCell<Option<Rc<crate::hacks::SheetUi>>>,
    pub(crate) hacks_filter: RefCell<crate::hacks::Filter>,
    pub(crate) hacks_query: RefCell<String>,
    /// The gallery as compact rows instead of strips.
    pub(crate) hacks_rows: Cell<bool>,
    /// The hack whose sheet is open.
    pub(crate) sheet: RefCell<Option<String>>,
    /// Open as the quick menu: small, no header, tabs or keys line.
    menu: Cell<bool>,
    /// The header, tabs and keys line, hidden in the quick menu.
    chrome: Vec<gtk::Widget>,
}

impl Drawer {
    pub fn new(app: &gtk::Application, tx: async_channel::Sender<Msg>, layer: bool) -> Rc<Drawer> {
        let cfg = load_config();
        let window = gtk::ApplicationWindow::new(app);
        window.set_decorated(false);
        window.set_title(Some("Layover"));
        if layer {
            window.init_layer_shell();
            window.set_layer(Layer::Overlay);
            window.set_namespace(Some("layover"));
            for e in [LsEdge::Top, LsEdge::Bottom, LsEdge::Left, LsEdge::Right] {
                window.set_anchor(e, true);
            }
            window.set_exclusive_zone(0);
        }

        let lamp = glyph(MOON, &["lamp", "idle"]);
        lamp.set_valign(gtk::Align::Center);
        let brand = label("LAYOVER", &["brand"]);
        let sub = label("", &["sub"]);
        sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let who = gtk::Box::new(gtk::Orientation::Vertical, 0);
        who.append(&brand);
        who.append(&sub);
        who.set_hexpand(true);
        let chip = label("armed", &["chip", "idle"]);
        chip.set_valign(gtk::Align::Center);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        header.add_css_class("header");
        header.append(&lamp);
        header.append(&who);
        header.append(&chip);

        let notice = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Alert)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["notice"])
            .visible(false)
            .build();

        let tabrow =
            gtk::Box::builder().accessible_role(gtk::AccessibleRole::TabList).spacing(6).build();
        tabrow.add_css_class("tabs");
        tabrow.set_homogeneous(true);
        let tabs: Vec<(Tab, gtk::Button)> = Tab::ALL
            .iter()
            .map(|t| {
                let b = gtk::Button::builder()
                    .label(t.label())
                    .accessible_role(gtk::AccessibleRole::Tab)
                    .focus_on_click(false)
                    .build();
                tabrow.append(&b);
                (*t, b)
            })
            .collect();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_propagate_natural_height(true);
        scroll.set_child(Some(&content));

        let foot = label(
            "1-3 tabs \u{b7} n start \u{b7} h hold \u{b7} + \u{2212} longer/shorter \u{b7} r release \u{b7} Esc",
            &["footer"],
        );
        foot.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
        panel.add_css_class("panel");
        panel.append(&header);
        panel.append(&notice);
        panel.append(&tabrow);
        panel.append(&scroll);
        panel.append(&foot);

        let spring = Spring::new(&panel, Motion::PANEL);
        let stage = Stage::new(&spring, cfg.drawer.width, cfg.drawer.max_height, cfg.drawer.gap);
        window.set_child(Some(&stage));

        let outside = layer.then(|| Outside::new(&window, "layover"));
        let d = Rc::new(Drawer {
            window,
            outside,
            tx,
            stage,
            spring,
            visible: Cell::new(false),
            snap: RefCell::new(None),
            cfg: RefCell::new(cfg),
            tab: Cell::new(Tab::Now),
            tabs,
            lamp,
            sub,
            chip,
            notice,
            content,
            wear: RefCell::new(WearCache::load(&paths::wear_cache())),
            measure: RefCell::new(None),
            online: Cell::new(false),
            pending: RefCell::default(),
            message: RefCell::new(None),
            message_timer: RefCell::new(None),
            rendered: RefCell::new(String::new()),
            thumbs: crate::thumbs::Store::new(),
            thumbs_started: Cell::new(false),
            thumbs_failed: Cell::new(false),
            thumbs_job: RefCell::new(None),
            shooting: Cell::new(false),
            hacks_ui: RefCell::new(None),
            sheet_ui: RefCell::new(None),
            hacks_filter: RefCell::new(crate::hacks::Filter::All),
            hacks_query: RefCell::new(String::new()),
            hacks_rows: Cell::new(false),
            sheet: RefCell::new(None),
            menu: Cell::new(false),
            chrome: vec![header.upcast(), tabrow.upcast(), foot.upcast()],
        });
        d.connect();
        d
    }

    fn connect(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.stage.connect_outside(move || {
            if let Some(d) = w.upgrade() {
                d.hide();
            }
        });
        if let Some(outside) = &self.outside {
            let w = Rc::downgrade(self);
            outside.connect(move || {
                if let Some(d) = w.upgrade() {
                    d.hide();
                }
            });
        }
        let w = Rc::downgrade(self);
        self.stage.connect_placed(move |(x, y)| {
            if let Some(d) = w.upgrade() {
                d.spring.set_origin(x, y);
                if let Some(o) = &d.outside {
                    o.placed(d.stage.rect());
                }
            }
        });
        for (tab, b) in &self.tabs {
            let w = Rc::downgrade(self);
            let tab = *tab;
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade() {
                    d.set_tab(tab);
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        let w = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(d) = w.upgrade() else { return glib::Propagation::Proceed };
            d.key(key)
        });
        self.window.add_controller(keys);
        // Another desktop shape makes every picture stale: draw them again
        // the next time the gallery is up.
        if let Some(display) = gdk::Display::default() {
            let w = Rc::downgrade(self);
            display.monitors().connect_items_changed(move |_, _, _, _| {
                if let Some(d) = w.upgrade() {
                    d.thumbs_started.set(false);
                }
            });
        }
    }

    pub fn handle(self: &Rc<Self>, msg: Msg) {
        match msg {
            Msg::OtherDrawerOpened => self.hide(),
            Msg::Event(BoardEvent::Snapshot { snapshot }) => {
                if !self.online.replace(true) {
                    self.drop_notice();
                }
                self.yield_thumbs(&snapshot);
                *self.snap.borrow_mut() = Some(*snapshot);
                if self.visible.get() {
                    self.render();
                }
            }
            Msg::Disconnected => {
                self.online.set(false);
                self.drop_notice();
                if self.visible.get() {
                    self.render();
                }
            }
            Msg::Event(BoardEvent::Show { anchor }) => self.show(anchor),
            Msg::Event(BoardEvent::Toggle { anchor }) => {
                if self.visible.get() && !self.menu.get() {
                    self.hide();
                } else if !(self.swallow_toggle() && !self.menu.get()) {
                    self.show(anchor);
                }
            }
            Msg::Event(BoardEvent::Menu { anchor }) => {
                if self.visible.get() && self.menu.get() {
                    self.hide();
                } else if !(self.swallow_toggle() && self.menu.get()) {
                    self.show_menu(anchor);
                }
            }
            Msg::Event(BoardEvent::Hide) => self.hide(),
            Msg::Reload => {
                let cfg = load_config();
                crate::linux::apply_font(&cfg);
                self.stage.set_geometry(cfg.drawer.width, cfg.drawer.max_height, cfg.drawer.gap);
                *self.cfg.borrow_mut() = cfg;
                *self.wear.borrow_mut() = WearCache::load(&paths::wear_cache());
                if self.visible.get() {
                    self.render();
                }
            }
            Msg::MeasureLine(line) => {
                if measured_one(&line)
                    && let Some(m) = self.measure.borrow_mut().as_mut()
                {
                    m.done = (m.done + 1).min(m.total);
                }
                self.sync_measure();
            }
            Msg::Measured(outcome) => {
                self.measure.replace(None);
                *self.wear.borrow_mut() = WearCache::load(&paths::wear_cache());
                match outcome {
                    // 1 is a hack over its budget, which is an answer.
                    Outcome::Exited { code: 0 | 1, .. } => {
                        self.flash("Measured against your budget.".into(), false)
                    }
                    Outcome::Cancelled => self.flash("Stopped measuring.".into(), false),
                    failed => self.flash(
                        format!("The wear test didn't finish: {}", why(failed, "layover wear")),
                        true,
                    ),
                }
                self.sync_measure();
                if self.visible.get() {
                    self.render();
                }
            }
            Msg::Notice(text, error) => self.flash(text, error),
            Msg::ThumbsChanged => {
                self.thumbs.refresh();
            }
            Msg::ThumbsDone(outcome) => {
                self.thumbs_job.replace(None);
                match outcome {
                    Outcome::Cancelled | Outcome::Exited { code: 0, .. } => {}
                    failed => {
                        self.thumbs_failed.set(true);
                        self.flash(
                            format!(
                                "Couldn't draw the thumbnails: {}",
                                why(failed, "layover thumbs")
                            ),
                            true,
                        );
                    }
                }
            }
        }
    }

    pub(crate) fn send(self: &Rc<Self>, req: Request) {
        self.send_then(req, |_, _| {});
    }

    /// Sends `req` off the main thread. A refusal shows in the daemon's own
    /// words; `done` then hears whether it was taken.
    pub(crate) fn send_then(
        self: &Rc<Self>,
        req: Request,
        done: impl FnOnce(&Rc<Drawer>, bool) + 'static,
    ) {
        if !self.online.get() {
            self.flash(NOT_RUNNING.into(), true);
            return done(self, false);
        }
        let answer = crate::linux::request(req);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let got = answer.recv().await.unwrap_or_else(|_| Err(NOT_RUNNING.into()));
            let Some(d) = w.upgrade() else { return };
            let ok = got.is_ok();
            if let Err(e) = got {
                d.flash(e, true);
            }
            done(&d, ok);
        });
    }

    /// Sends `req` and closes once the daemon took it: a refusal stays on
    /// screen.
    fn send_and_hide(self: &Rc<Self>, req: Request) {
        self.send_then(req, |d, ok| {
            if ok {
                d.hide();
            }
        });
    }

    pub(crate) fn flash(self: &Rc<Self>, text: String, error: bool) {
        *self.message.borrow_mut() = Some((text, error));
        if let Some(id) = self.message_timer.borrow_mut().take() {
            id.remove();
        }
        // While hidden it waits: the time starts once it is seen.
        if self.visible.get() {
            self.time_notice(error);
        }
        self.render_notice();
    }

    /// What it says is about a daemon that has gone, or has come back.
    fn drop_notice(&self) {
        if let Some(id) = self.message_timer.borrow_mut().take() {
            id.remove();
        }
        self.message.borrow_mut().take();
        self.render_notice();
    }

    /// Starts the notice's time.
    fn time_notice(self: &Rc<Self>, error: bool) {
        let w = Rc::downgrade(self);
        let stays = if error { ERROR_FOR } else { NOTICE_FOR };
        let id = glib::timeout_add_local_once(stays, move || {
            let Some(d) = w.upgrade() else { return };
            d.message_timer.borrow_mut().take();
            d.message.borrow_mut().take();
            d.render_notice();
        });
        *self.message_timer.borrow_mut() = Some(id);
    }

    fn render_notice(&self) {
        let offline = || {
            (!self.online.get() && !self.shooting.get()).then(|| {
                let kept = if self.snap.borrow().is_some() {
                    " The hacks and history here are from before it stopped."
                } else {
                    ""
                };
                (format!("{NOT_RUNNING}{kept} Changes work again once it is back."), true)
            })
        };
        let msg = self.message.borrow().clone().or_else(offline);
        self.notice.set_visible(msg.is_some());
        if let Some((text, error)) = msg {
            self.notice.set_label(&text);
            if error {
                self.notice.add_css_class("error");
            } else {
                self.notice.remove_css_class("error");
            }
        }
    }

    fn key(self: &Rc<Self>, key: gdk::Key) -> glib::Propagation {
        if self.menu.get() {
            match key {
                gdk::Key::Escape => self.hide(),
                gdk::Key::n => self.start_now(),
                gdk::Key::a => self.audition(None),
                gdk::Key::o => self.show(None),
                gdk::Key::r => self.send_and_hide(Request::Release),
                gdk::Key::h => self.send_and_hide(Request::Hold { secs: 3600 }),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        if self.tab.get() == Tab::Hacks && self.sheet_key(key) {
            return glib::Propagation::Stop;
        }
        match key {
            gdk::Key::a if self.tab.get() == Tab::Hacks => self.audition(None),
            gdk::Key::slash if self.tab.get() == Tab::Hacks => {
                if let Some(ui) = self.hacks_ui.borrow().as_ref() {
                    ui.search.grab_focus();
                }
            }
            gdk::Key::Escape => self.hide(),
            gdk::Key::_1 => self.set_tab(Tab::Now),
            gdk::Key::_2 => self.set_tab(Tab::Hacks),
            gdk::Key::_3 => self.set_tab(Tab::History),
            gdk::Key::n => self.start_now(),
            gdk::Key::h => self.send(Request::Hold { secs: 3600 }),
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                self.send(Request::Extend { secs: 900 })
            }
            gdk::Key::minus | gdk::Key::KP_Subtract => self.send(Request::Extend { secs: -900 }),
            gdk::Key::r => self.send(Request::Release),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    /// The saver needs the screen: the drawer closes as it starts.
    pub(crate) fn start_now(self: &Rc<Self>) {
        self.send_and_hide(Request::Now);
    }

    fn show(self: &Rc<Self>, anchor: Option<Anchor>) {
        self.set_menu(false);
        self.open(anchor);
    }

    fn show_menu(self: &Rc<Self>, anchor: Option<Anchor>) {
        self.set_menu(true);
        self.open(anchor);
    }

    /// Switches between the drawer and the quick menu.
    fn set_menu(self: &Rc<Self>, on: bool) {
        if self.menu.replace(on) == on && self.visible.get() {
            return;
        }
        for w in &self.chrome {
            w.set_visible(!on);
        }
        let cfg = self.cfg.borrow();
        let width = if on { MENU_WIDTH } else { cfg.drawer.width };
        self.stage.set_geometry(width, cfg.drawer.max_height, cfg.drawer.gap);
        self.rendered.borrow_mut().clear();
    }

    fn open(self: &Rc<Self>, anchor: Option<Anchor>) {
        if let Some(o) = &self.outside {
            o.opened();
        }
        if let Some(name) = anchor.as_ref().and_then(|a| a.monitor.clone())
            && let Some(m) = find_monitor(&name)
        {
            self.window.set_monitor(Some(&m));
        }
        self.stage.set_anchor(anchor);
        let was_visible = self.visible.replace(true);
        self.render();
        self.window.set_visible(true);
        self.window.present();
        if !was_visible {
            bar_anchor::drawers::opened("layover");
            crate::linux::tell_visible(true);
            self.spring.play_in(0);
        }
    }

    /// Whether a toggle is the rest of the click on the bar icon that closed
    /// the drawer (or the quick menu: `menu` still says which).
    fn swallow_toggle(&self) -> bool {
        self.outside.as_ref().is_some_and(|o| o.swallow_toggle())
    }

    fn hide(self: &Rc<Self>) {
        if !self.visible.replace(false) {
            return;
        }
        if let Some(o) = &self.outside {
            o.closing();
        }
        crate::linux::tell_visible(false);
        let w = Rc::downgrade(self);
        self.spring.play_out(move || {
            if let Some(d) = w.upgrade()
                && !d.visible.get()
            {
                d.window.set_visible(false);
            }
        });
    }

    fn set_tab(self: &Rc<Self>, tab: Tab) {
        if tab != self.tab.get() {
            self.sheet.replace(None);
            if self.thumbs_failed.take() {
                // A run that failed gets another go.
                self.thumbs_started.set(false);
            }
        }
        self.tab.set(tab);
        self.render();
    }

    pub(crate) fn render(self: &Rc<Self>) {
        let snap = match self.snap.borrow().clone() {
            Some(s) if self.online.get() => s,
            last => without_daemon(last),
        };
        set_status(&self.lamp, status(&snap));
        set_status(&self.chip, status(&snap));
        self.chip.set_label(&snap.state);
        self.sub.set_label(&snap.summary);
        for (t, b) in &self.tabs {
            let on = *t == self.tab.get();
            if on {
                b.add_css_class("active");
            } else {
                b.remove_css_class("active");
            }
            b.update_state(&[gtk::accessible::State::Selected(Some(on))]);
        }
        name(&self.content, self.tab.get().label());
        let waiting = self.message.borrow().as_ref().map(|(_, error)| *error);
        if let Some(error) = waiting
            && self.message_timer.borrow().is_none()
        {
            self.time_notice(error);
        }
        self.render_notice();
        // Each tab redraws only for what it shows: the gallery must not
        // jump each minute the idle count moves.
        let shown = match self.tab.get() {
            Tab::Hacks => serde_json::to_string(&(&snap.hacks, &snap.hack, snap.up_next.first()))
                .unwrap_or_default(),
            Tab::History => serde_json::to_string(&(&snap.history, &snap.day)).unwrap_or_default(),
            Tab::Now => serde_json::to_string(&snap).unwrap_or_default(),
        };
        if self.menu.get() {
            let key = format!("menu|{}", serde_json::to_string(&snap).unwrap_or_default());
            if *self.rendered.borrow() != key {
                *self.rendered.borrow_mut() = key;
                let focus = self.focused_name();
                clear(&self.content);
                self.render_menu(&snap);
                self.refocus(focus);
            }
            return;
        }
        let key = format!(
            "{:?}|{:?}|{:?}|{}|{}|{:?}|{}|{:?}|{:?}|{}",
            self.tab.get(),
            self.sheet.borrow(),
            self.hacks_filter.borrow(),
            self.hacks_query.borrow(),
            self.hacks_rows.get(),
            self.wear.borrow().as_ref().map(|w| {
                (w.measured_at, w.hacks.iter().map(|r| r.measured_at).max(), w.hacks.len())
            }),
            self.online.get(),
            self.cfg.borrow().drawer.width,
            self.cfg.borrow().care,
            shown,
        );
        if *self.rendered.borrow() == key {
            return;
        }
        *self.rendered.borrow_mut() = key;
        match self.tab.get() {
            Tab::Now => {
                let focus = self.focused_name();
                clear(&self.content);
                self.render_now(&snap);
                self.refocus(focus);
            }
            Tab::Hacks => self.render_hacks(&snap),
            Tab::History => {
                clear(&self.content);
                self.render_history(&snap)
            }
        }
    }

    /// The name of the focused control in the content, if it has one: these
    /// tabs are drawn again as minutes pass, and the keyboard must not lose
    /// its place.
    fn focused_name(&self) -> Option<String> {
        let focus = GtkWindowExt::focus(&self.window)?;
        let name = focus.widget_name().to_string();
        (focus.is_ancestor(&self.content) && name.starts_with("do-")).then_some(name)
    }

    fn refocus(&self, name: Option<String>) {
        fn find(w: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
            if w.widget_name() == name {
                return Some(w.clone());
            }
            let mut c = w.first_child();
            while let Some(child) = c {
                if let Some(found) = find(&child, name) {
                    return Some(found);
                }
                c = child.next_sibling();
            }
            None
        }
        if let Some(name) = name
            && let Some(w) = find(self.content.upcast_ref(), &name)
        {
            w.grab_focus();
        }
    }

    fn render_now(self: &Rc<Self>, s: &Snapshot) {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.add_css_class("card");
        card.add_css_class(status(s).class());
        card.append(&label("THE IDLE LINE", &["t-label"]));
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        head.append(&label(&s.headline, &["big", status(s).class()]));
        let aside = match (s.hold_mins, s.state.as_str()) {
            (Some(m), _) => format!("for {}", mins(m)),
            (None, "armed") if s.idle_mins > 0 => format!("idle {}", mins(s.idle_mins)),
            _ => String::new(),
        };
        if !aside.is_empty() {
            let a = label(&aside, &["dim", "aside"]);
            a.set_valign(gtk::Align::Baseline);
            head.append(&a);
        }
        card.append(&head);
        card.append(&wrapped(&s.reason, &["reason"]));
        if let Some(why) = &s.cheap {
            card.append(&wrapped(
                &format!(
                    "Cheap mode: {why}. The saver draws at half rate, half size and three quarters of the brightness."
                ),
                &["cheap"],
            ));
        }
        if let Some(h) = &s.hack {
            card.append(&label(&format!("Showing {h}"), &["showing"]));
        }
        if s.state != "off" {
            let counting = matches!(s.state.as_str(), "armed" | "saver");
            let rail = crate::rail::Rail::new(&s.rail, s.idle_mins, counting, s.state == "held");
            rail.set_margin_top(6);
            card.append(&rail);
        }
        if s.stations.iter().any(|st| st.name == "Lock screen off" && st.on) {
            let still =
                s.stations.iter().find(|st| st.name == "Lock screen off").map(|st| st.at.clone());
            card.append(&label(
                &format!("A still lock screen goes dark after {}.", still.unwrap_or_default()),
                &["dim", "small"],
            ));
        }
        self.content.append(&card);

        self.content.append(&self.holds_card(s));
        if !s.up_next.is_empty() {
            self.content.append(&self.next_card(s));
        }

        if !s.loosened.is_empty() {
            let loose = gtk::Box::new(gtk::Orientation::Vertical, 6);
            loose.add_css_class("card");
            loose.add_css_class("loose");
            loose.append(&label("LOOSER THAN SHIPPED", &["t-label", "head"]));
            for l in &s.loosened {
                loose.append(&wrapped(
                    &format!("{} = {} (shipped {})", l.key, l.value, l.shipped),
                    &["key"],
                ));
                loose.append(&wrapped(&l.why, &["why"]));
            }
            self.content.append(&loose);
        }
    }

    /// The quick menu: where the line is, holds, and the few things done
    /// from the lamp.
    fn render_menu(self: &Rc<Self>, s: &Snapshot) {
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.append(&label(&s.headline, &["menu-state", status(s).class()]));
        let aside = match (s.hold_mins, s.rail.saver) {
            (Some(m), _) => format!("{} left", mins(m)),
            (None, Some(at)) if s.state == "armed" => {
                format!("saver in {}", mins(at.saturating_sub(s.idle_mins)))
            }
            _ => String::new(),
        };
        head.append(&label(&aside, &["dim", "small"]));
        self.content.append(&head);
        self.content.append(&label("Hold everything for", &["dim", "small"]));
        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        chips.set_homogeneous(true);
        chips.add_css_class("hold-chips");
        for (text, secs) in [("30m", 1800), ("1h", 3600), ("2h", 7200), ("4h", 14400)] {
            let b = hold_button(text, secs);
            b.set_sensitive(s.state != "off");
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade() {
                    d.send_and_hide(Request::Hold { secs });
                }
            });
            chips.append(&b);
        }
        self.content.append(&chips);
        let items = gtk::Box::new(gtk::Orientation::Vertical, 2);
        items.add_css_class("menu-items");
        let item = |text: &str, key: &str, enabled: bool, f: MenuAction| {
            let b = gtk::Button::new();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let t = label(text, &[]);
            t.set_hexpand(true);
            row.append(&t);
            row.append(&label(key, &["badge", "key"]));
            b.set_child(Some(&row));
            b.set_widget_name(&format!("do-menu-{key}"));
            name(&b, text);
            b.update_property(&[gtk::accessible::Property::KeyShortcuts(key)]);
            b.set_sensitive(enabled);
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade() {
                    f(&d);
                }
            });
            items.append(&b);
        };
        let can_start = !matches!(s.state.as_str(), "saver" | "dark" | "off") && !s.locked;
        item("Start saver now", "n", can_start, Box::new(|d| d.start_now()));
        item("Audition hacks\u{2026}", "a", s.state != "off", Box::new(|d| d.audition(None)));
        item("Open the drawer", "o", true, Box::new(|d| d.show(None)));
        item(
            if s.manual_hold { "Release your hold" } else { "Release (nothing held)" },
            "r",
            s.manual_hold,
            Box::new(|d| d.send_and_hide(Request::Release)),
        );
        self.content.append(&items);
    }

    fn holds_card(self: &Rc<Self>, s: &Snapshot) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("card");
        card.append(&label("WHAT HOLDS THE LINE", &["t-label"]));
        if s.holding.is_empty() {
            card.append(&label("Nothing holds it.", &["dim", "small"]));
        }
        for h in &s.holding {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let dot = glyph("\u{25cf}", &["hold-dot", if h.mine { "mine" } else { "theirs" }]);
            dot.set_valign(gtk::Align::Start);
            row.append(&dot);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 1);
            text.set_hexpand(true);
            text.append(&wrapped(&h.what, &["hold-what"]));
            text.append(&wrapped(&h.effect, &["why"]));
            row.append(&text);
            if h.mine {
                let b = gtk::Button::with_label("Release");
                b.set_widget_name("do-release");
                name(&b, "Release your hold");
                b.set_valign(gtk::Align::Center);
                let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                buttons.add_css_class("actions");
                let w = Rc::downgrade(self);
                b.connect_clicked(move |_| {
                    if let Some(d) = w.upgrade() {
                        d.send(Request::Release);
                    }
                });
                buttons.append(&b);
                row.append(&buttons);
            }
            card.append(&row);
        }
        card.append(&label(
            if s.hold_mins.is_some() {
                "Hold everything for, from now"
            } else {
                "Hold everything for"
            },
            &["dim", "small"],
        ));
        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        chips.set_homogeneous(true);
        chips.add_css_class("hold-chips");
        for (text, secs) in [("30m", 1800), ("1h", 3600), ("2h", 7200), ("4h", 14400)] {
            let b = hold_button(text, secs);
            b.set_focus_on_click(false);
            b.set_sensitive(s.state != "off");
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade() {
                    d.send(Request::Hold { secs });
                }
            });
            chips.append(&b);
        }
        card.append(&chips);
        card
    }

    fn next_card(self: &Rc<Self>, s: &Snapshot) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("card");
        card.append(&label("UP NEXT", &["t-label"]));
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let width = self.cfg.borrow().drawer.width - 28.0 - 24.0;
        let small = (width - 18.0) / 5.0;
        for (i, id) in s.up_next.iter().take(4).enumerate() {
            let w = if i == 0 { small * 2.0 } else { small };
            let b = gtk::Box::new(gtk::Orientation::Vertical, 3);
            b.set_size_request(w as i32, -1);
            let pic = crate::thumbs::picture(&self.thumbs, id, Shot::Still, w, Plays::Hovered);
            if i > 0 {
                pic.add_css_class("later");
            }
            b.append(&pic);
            let hack =
                s.hacks.iter().find(|h| &h.id == id).map(|h| h.name.clone()).unwrap_or_default();
            pic.set_alternative_text(Some(&hack));
            let n = label(&hack, &[if i == 0 { "next-name" } else { "kind" }]);
            n.set_ellipsize(gtk::pango::EllipsizeMode::End);
            n.set_max_width_chars(1);
            n.set_hexpand(true);
            b.append(&n);
            strip.append(&b);
        }
        card.append(&strip);
        card.append(&wrapped(
            "Each hands off after its turn (text sooner), then the screens go dark.",
            &["dim", "small"],
        ));
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        buttons.add_css_class("actions");
        let start = gtk::Button::with_label("Start saver now");
        start.add_css_class("primary");
        start.set_hexpand(true);
        start.set_widget_name("do-start");
        start.set_sensitive(!matches!(s.state.as_str(), "saver" | "dark" | "off") && !s.locked);
        let w = Rc::downgrade(self);
        start.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.start_now();
            }
        });
        buttons.append(&start);
        let skip = gtk::Button::with_label("Skip");
        skip.set_widget_name("do-skip");
        skip.set_tooltip_text(Some("Start the next run with the hack after this one"));
        skip.set_sensitive(s.state != "off");
        let w = Rc::downgrade(self);
        skip.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.send(Request::Next { hack: None });
            }
        });
        buttons.append(&skip);
        card.append(&buttons);
        card
    }

    fn render_history(self: &Rc<Self>, s: &Snapshot) {
        let today = gtk::Box::new(gtk::Orientation::Vertical, 7);
        today.add_css_class("card");
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let t = label("TODAY", &["t-label"]);
        t.set_hexpand(true);
        head.append(&t);
        let d = &s.day;
        head.append(&label(
            &format!(
                "saver {} \u{b7} held {} \u{b7} dark {}",
                mins(d.saver_mins),
                mins(d.held_mins),
                mins(d.dark_mins)
            ),
            &["dim", "small"],
        ));
        today.append(&head);
        today.append(&crate::day::DayStrip::new(d));
        let hours = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hours.set_homogeneous(true);
        for (i, h) in ["00", "06", "12", "18", "24"].iter().enumerate() {
            let l = label(h, &["hour"]);
            l.set_xalign(i as f32 / 4.0);
            hours.append(&l);
        }
        today.append(&hours);
        let legend = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        for (state, name) in
            [("armed", "armed"), ("saver", "saver"), ("held", "held"), ("dark", "dark")]
        {
            let item = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            // Dark stretches are outlined, not filled.
            let mark = if state == "dark" { "\u{25a1}" } else { "\u{25a0}" };
            let swatch = glyph(mark, &["swatch", &format!("day-{state}")]);
            item.append(&swatch);
            item.append(&label(name, &["dim", "small"]));
            legend.append(&item);
        }
        today.append(&legend);
        self.content.append(&today);

        if s.history.is_empty() {
            let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
            card.add_css_class("card");
            card.append(&wrapped(
                "Nothing yet. Every saver, hold, lock and screens off shows up here with why.",
                &["dim"],
            ));
            self.content.append(&card);
            return;
        }
        let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        card.add_css_class("card");
        for e in &s.history {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let time = label(&e.time, &["hist-time"]);
            time.set_valign(gtk::Align::Start);
            row.append(&time);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 1);
            text.set_hexpand(true);
            text.append(&wrapped(&e.what, &["hist-what"]));
            if !e.why.is_empty() {
                text.append(&wrapped(&e.why, &["hist-why"]));
            }
            if !e.hacks.is_empty() {
                let film = gtk::Box::new(gtk::Orientation::Horizontal, 3);
                film.set_margin_top(4);
                for id in e.hacks.iter().take(5) {
                    let pic =
                        crate::thumbs::picture(&self.thumbs, id, Shot::Still, 48.0, Plays::Hovered);
                    pic.set_size_request(48, pic.height_request());
                    let hack =
                        s.hacks.iter().find(|h| &h.id == id).map(|h| h.name.as_str()).unwrap_or(id);
                    pic.set_tooltip_text(Some(hack));
                    pic.set_alternative_text(Some(hack));
                    film.append(&pic);
                }
                text.append(&film);
            }
            row.append(&text);
            card.append(&row);
        }
        self.content.append(&card);
    }

    /// Runs `layover wear` for `ids` (none: every hack) in the background;
    /// its lines come back as progress.
    pub(crate) fn start_measure(self: &Rc<Self>, ids: Vec<String>) {
        if self.measure.borrow().is_some() {
            return;
        }
        let every = self.snap.borrow().as_ref().map(|s| s.hacks.len()).unwrap_or(0);
        let total = if ids.is_empty() { every } else { ids.len() };
        let mut args = vec!["wear".to_string(), "--minutes".into(), MEASURE_MINUTES.into()];
        args.extend(ids);
        let (lines, done) = (self.tx.clone(), self.tx.clone());
        let job = Job::start(
            layover_exe(),
            args,
            Pace::Nice,
            move |l| drop(lines.send_blocking(Msg::MeasureLine(l))),
            move |o| drop(done.send_blocking(Msg::Measured(o))),
        );
        *self.measure.borrow_mut() = Some(Measure { job, done: 0, total });
        self.sync_measure();
    }

    pub(crate) fn cancel_measure(&self) {
        if let Some(m) = self.measure.borrow().as_ref() {
            m.job.cancel();
        }
    }

    /// "Measuring 3 of 62", while `layover wear` runs.
    pub(crate) fn measure_progress(&self) -> Option<String> {
        let m = self.measure.borrow();
        let m = m.as_ref()?;
        Some(match m.total {
            0 | 1 => "Measuring\u{2026}".into(),
            n => format!("Measuring {} of {n}", (m.done + 1).min(n)),
        })
    }

    /// Closes the drawer and shows one hack for a while.
    pub(crate) fn preview(self: &Rc<Self>, id: &str) {
        let args = ["saver", "--hack", id, "--for", PREVIEW];
        self.on_the_screen("preview", args.map(String::from).to_vec());
    }

    /// Closes the drawer and steps through every hack on the screen, from
    /// `from` or the first.
    pub(crate) fn audition(self: &Rc<Self>, from: Option<String>) {
        let mut args = vec!["audition".to_string()];
        if let Some(id) = from {
            args.extend(["--from".into(), id]);
        }
        self.on_the_screen("Audition", args);
    }

    /// Closes the drawer and runs `layover` with `args`, which takes the
    /// screen. A failure waits in the drawer's notice.
    fn on_the_screen(self: &Rc<Self>, what: &'static str, args: Vec<String>) {
        self.hide();
        // The GPU is for what is on screen.
        self.stop_thumbs();
        let tx = self.tx.clone();
        // Let the drawer's close animation finish first.
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            std::thread::spawn(move || {
                let run = std::process::Command::new(layover_exe())
                    .args(&args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .output();
                let failed = match run {
                    Ok(o) if o.status.code().is_some_and(|c| c >= 2) => {
                        let said = String::from_utf8_lossy(&o.stderr);
                        let said = said.lines().rev().find(|l| !l.trim().is_empty());
                        Some(said.unwrap_or("it failed").to_string())
                    }
                    Ok(_) => None,
                    Err(e) => Some(e.to_string()),
                };
                if let Some(e) = failed {
                    let _ =
                        tx.send_blocking(Msg::Notice(format!("The {what} didn't run: {e}"), true));
                }
            });
        });
    }

    /// Draws the panel for `snap` on `tab` into a PNG, then quits.
    pub fn shoot(
        self: &Rc<Self>,
        out: String,
        snap: Option<Snapshot>,
        tab: Option<String>,
        app: gtk::Application,
    ) {
        self.online.set(snap.is_some());
        *self.snap.borrow_mut() = snap;
        self.shooting.set(true);
        let menu = tab.as_deref() == Some("menu");
        let tab = match tab.as_deref() {
            Some("hacks") => Tab::Hacks,
            Some("hacks-list") => {
                self.hacks_rows.set(true);
                Tab::Hacks
            }
            Some(t) if t.starts_with("sheet:") => {
                *self.sheet.borrow_mut() = Some(t["sheet:".len()..].to_string());
                Tab::Hacks
            }
            Some("history") => Tab::History,
            _ => Tab::Now,
        };
        self.tab.set(tab);
        // No layer surface here: give the window room for the panel.
        let width = self.cfg.borrow().drawer.width as i32 + 48;
        self.window.set_default_size(width, 980);
        if menu {
            self.show_menu(None);
        } else {
            self.show(None);
        }
        let d = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(1200), move || {
            d.spring.settle();
            let tries = Rc::new(Cell::new(0));
            glib::timeout_add_local(Duration::from_millis(100), move || {
                let widget: gtk::Widget = d.spring.clone().upcast();
                let (wd, ht) = (widget.width(), widget.height());
                let paintable = gtk::WidgetPaintable::new(Some(&widget));
                let snapshot = gtk::Snapshot::new();
                paintable.snapshot(&snapshot, wd as f64, ht as f64);
                tries.set(tries.get() + 1);
                match (snapshot.to_node(), widget.native().and_then(|n| n.renderer())) {
                    (Some(node), Some(renderer)) => {
                        let tex = renderer.render_texture(&node, None);
                        match tex.save_to_png(&out) {
                            Ok(()) => println!("{out} {wd}x{ht}"),
                            Err(e) => eprintln!("layover-board: {e}"),
                        }
                    }
                    _ if tries.get() < 50 => return glib::ControlFlow::Continue,
                    _ => eprintln!("layover-board: nothing to draw ({wd}x{ht})"),
                }
                app.quit();
                glib::ControlFlow::Break
            });
        });
    }
}

/// A button that holds everything for `secs`.
fn hold_button(text: &str, secs: u64) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.set_widget_name(&format!("do-hold-{text}"));
    let long = match secs / 3600 {
        0 => format!("{} minutes", secs / 60),
        1 => "1 hour".into(),
        h => format!("{h} hours"),
    };
    name(&b, &format!("Hold everything for {long}"));
    b
}

/// Why a job failed, in a few words.
fn why(outcome: Outcome, program: &str) -> String {
    match outcome {
        Outcome::Exited { code, said } if said.is_empty() => format!("{program} ended with {code}"),
        Outcome::Exited { said, .. } => said,
        Outcome::Killed => format!("{program} was killed"),
        Outcome::Cancelled => "it was stopped".into(),
        Outcome::NotStarted(e) => format!("{program}: {e}"),
    }
}

/// Minutes as the lamp writes them: "9m", "1h", "1h15m".
pub(crate) fn mins(m: u64) -> String {
    match (m / 60, m % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h{m}m"),
    }
}

/// Local time of a Unix second as `14:02`.
pub fn local_time(unix: u64) -> String {
    glib::DateTime::from_unix_local(unix as i64)
        .ok()
        .and_then(|d| d.format("%H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use layover_core::board::HackView;

    #[test]
    fn a_hack_is_measured_when_its_heat_map_is_written() {
        assert!(measured_one("  passes \u{b7} heat map /x/starfield.png"));
        assert!(measured_one("  heat map /x/starfield.png"));
        assert!(!measured_one("starfield: average 4.1%, longest lit dwell 2s, hottest area 9%"));
        assert!(!measured_one("  FAILS: starfield: average 40% is over 25%"));
        assert!(!measured_one(""));
    }

    #[test]
    fn without_a_daemon_nothing_runs_or_holds() {
        let last = Snapshot {
            state: "held".into(),
            manual_hold: true,
            hold_mins: Some(20),
            up_next: vec!["a".into()],
            hacks: vec![HackView {
                id: "a".into(),
                name: "A".into(),
                about: String::new(),
                credit: String::new(),
                weight: layover_core::config::Weight::Sometimes,
                kind: "Lines".into(),
                wear_key: String::new(),
            }],
            ..Default::default()
        };
        let s = without_daemon(Some(last));
        assert_eq!(s.state, "off");
        assert!(!s.manual_hold && s.hold_mins.is_none() && s.up_next.is_empty());
        assert!(s.reason.contains("isn't running"));
        assert_eq!(s.hacks.len(), 1, "the gallery stays to look at");
        assert_eq!(without_daemon(None).state, "off");
    }

    #[test]
    fn failures_say_why() {
        let exited = |said: &str| Outcome::Exited { code: 2, said: said.into() };
        assert_eq!(why(exited("layover: no adapter"), "layover wear"), "layover: no adapter");
        assert_eq!(why(exited(""), "layover wear"), "layover wear ended with 2");
        assert_eq!(why(Outcome::Killed, "layover wear"), "layover wear was killed");
    }
}
