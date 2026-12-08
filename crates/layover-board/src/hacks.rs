//! The Hacks tab: a gallery of every hack with its picture, a switch to
//! take it out of the rotation and a star to bring it up twice a round, and
//! a sheet per hack with its loop, how it changes, how often it comes up and
//! its wear numbers against the budget.
//!
//! The gallery and the open sheet are built once and then updated in place:
//! a star or a switch must not lose focus or decode a picture again.

use crate::drawer::{Drawer, Msg, clear, label, name, set_picked, wrapped};
use crate::job::{Job, Pace};
use crate::thumbs::{self, Plays};
use gtk::glib;
use gtk::prelude::*;
use layover_core::board::{HackView, Snapshot};
use layover_core::config::Weight;
use layover_core::paths;
use layover_core::protocol::Request;
use layover_core::thumbs::Shot;
use layover_core::wear_cache::WearRow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The gallery's widgets.
pub struct HacksUi {
    pub root: gtk::Box,
    pub search: gtk::SearchEntry,
    chips: gtk::FlowBox,
    chip_of: Vec<(Filter, gtk::Button, gtk::FlowBoxChild)>,
    count: gtk::Label,
    strips: gtk::Button,
    rows: gtk::Button,
    list: gtk::Box,
    none: gtk::Label,
    items: RefCell<Vec<Item>>,
    /// What the items were laid out for: another one builds them again.
    built: RefCell<String>,
    pub(crate) measure: MeasureUi,
}

/// A card or a row of the gallery.
struct Item {
    id: String,
    root: gtk::Box,
    open: gtk::Button,
    badge: gtk::Label,
    sub: gtk::Label,
    mark: gtk::Label,
    star: gtk::ToggleButton,
    switch: gtk::Switch,
}

/// The sheet's widgets that change while it is open.
pub struct SheetUi {
    id: String,
    width: f64,
    root: gtk::Box,
    back: gtk::Button,
    at: gtk::Label,
    showing: gtk::Label,
    weights: Vec<(Weight, gtk::Button)>,
    odds: gtk::Label,
    pin: gtk::Button,
    wear: gtk::Box,
    /// What the wear card shows, so it is drawn again only for news.
    worn: RefCell<String>,
    pub(crate) measure: MeasureUi,
}

/// A Measure button, and Cancel beside it while `layover wear` runs.
pub(crate) struct MeasureUi {
    start: gtk::Button,
    cancel: gtk::Button,
    idle: &'static str,
}

impl MeasureUi {
    fn sync(&self, progress: Option<&str>) {
        self.start.set_label(progress.unwrap_or(self.idle));
        // Focus follows the button that can be pressed.
        match progress {
            Some(_) => {
                self.cancel.set_visible(true);
                if self.start.has_focus() {
                    self.cancel.grab_focus();
                }
                self.start.set_sensitive(false);
            }
            None => {
                self.start.set_sensitive(true);
                if self.cancel.has_focus() {
                    self.start.grab_focus();
                }
                self.cancel.set_visible(false);
            }
        }
    }
}

/// Which hacks the gallery shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    On,
    Off,
    Starred,
    Kind(String),
}

impl Filter {
    fn keeps(&self, h: &HackView) -> bool {
        match self {
            Filter::All => true,
            Filter::On => h.weight != Weight::Never,
            Filter::Off => h.weight == Weight::Never,
            Filter::Starred => h.weight == Weight::Often,
            Filter::Kind(k) => &h.kind == k,
        }
    }
}

/// The families in the order the chips show them.
const KINDS: [&str; 7] = ["Fields", "3D", "Growth", "Particles", "Lines", "Pictures", "Text"];

fn kind_label(h: &HackView) -> String {
    match h.kind.as_str() {
        "3D" => "3D".into(),
        "Text" => "Text".into(),
        k => k.trim_end_matches('s').to_string(),
    }
}

/// What the wear test last said of a hack.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verdict {
    Passes,
    Fails,
    /// Measured on another shader, care pass or budget than now.
    Stale,
}

impl Verdict {
    fn of(row: &WearRow, h: &HackView) -> Verdict {
        // An older daemon sends no key: whether the row is stale is unknown.
        if !h.wear_key.is_empty() && row.key != h.wear_key {
            Verdict::Stale
        } else if row.failures.is_empty() {
            Verdict::Passes
        } else {
            Verdict::Fails
        }
    }

    fn text(self) -> &'static str {
        match self {
            Verdict::Passes => "passes",
            Verdict::Fails => "fails",
            Verdict::Stale => "stale, measure again",
        }
    }

    fn class(self) -> &'static str {
        match self {
            Verdict::Passes => "go",
            Verdict::Fails => "stop",
            Verdict::Stale => "caution",
        }
    }
}

fn set_text(l: &gtk::Label, text: &str) {
    if l.label() != text {
        l.set_label(text);
    }
}

fn badge_of(s: &Snapshot, h: &HackView) -> Option<&'static str> {
    if s.hack.as_deref() == Some(h.name.as_str()) {
        Some("ON SCREEN")
    } else if s.up_next.first() == Some(&h.id) {
        Some("UP NEXT")
    } else {
        None
    }
}

impl Drawer {
    /// Width of a card's picture: the panel less its padding and the
    /// card's.
    fn picture_width(&self) -> f64 {
        (self.cfg.borrow().drawer.width - 28.0 - 14.0).max(160.0)
    }

    pub(crate) fn render_hacks(self: &Rc<Self>, s: &Snapshot) {
        self.ensure_thumbs(s);
        let open = self.sheet.borrow().clone();
        if let Some(id) = open
            && let Some(i) = s.hacks.iter().position(|h| h.id == id)
        {
            self.render_sheet(s, i);
            return;
        }
        self.sheet.replace(None);
        self.sheet_ui.replace(None);
        let ui = self.hacks_ui();
        if self.content.first_child().as_ref() != Some(ui.root.upcast_ref()) {
            clear(&self.content);
            self.content.append(&ui.root);
        }
        self.fill_gallery(&ui, s);
    }

    /// Draws thumbnails that are missing or stale the first time the tab
    /// opens, in the background: after everything else, what the drawer
    /// shows first, and not while the saver has the screen.
    fn ensure_thumbs(self: &Rc<Self>, s: &Snapshot) {
        if self.thumbs_started.get()
            || self.shooting.get()
            || s.hacks.is_empty()
            || self.thumbs_job.borrow().is_some()
            || matches!(s.state.as_str(), "saver" | "dark")
        {
            return;
        }
        self.thumbs_started.set(true);
        let ids: Vec<&str> = s.hacks.iter().map(|h| h.id.as_str()).collect();
        if self.thumbs.missing(&ids) {
            self.flash(
                "Drawing a picture of each hack, a minute or two the first time.".into(),
                false,
            );
        }
        let first: Vec<String> =
            self.sheet.borrow().iter().chain(s.up_next.iter().take(4)).cloned().collect();
        let args = vec!["thumbs".into(), "--gentle".into(), format!("--first={}", first.join(","))];
        let (lines, done) = (self.tx.clone(), self.tx.clone());
        let job = Job::start(
            crate::drawer::layover_exe(),
            args,
            Pace::Idle,
            move |_| drop(lines.send_blocking(Msg::ThumbsChanged)),
            move |o| drop(done.send_blocking(Msg::ThumbsDone(o))),
        );
        *self.thumbs_job.borrow_mut() = Some(job);
    }

    /// Stops drawing thumbnails; the next visit to the tab goes on from
    /// there.
    pub(crate) fn stop_thumbs(&self) {
        if let Some(job) = self.thumbs_job.borrow().as_ref() {
            job.cancel();
            self.thumbs_started.set(false);
        }
    }

    /// Gives way when the saver takes the screen or the screens go dark.
    pub(crate) fn yield_thumbs(&self, s: &Snapshot) {
        if matches!(s.state.as_str(), "saver" | "dark") {
            self.stop_thumbs();
        }
    }

    fn measure_ui(self: &Rc<Self>, idle: &'static str, id: Option<&str>) -> MeasureUi {
        let start = gtk::Button::with_label(idle);
        let ids: Vec<String> = id.map(String::from).into_iter().collect();
        let w = Rc::downgrade(self);
        start.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.start_measure(ids.clone());
            }
        });
        let cancel = gtk::Button::with_label("Cancel");
        name(&cancel, "Cancel measuring");
        cancel.set_visible(false);
        let w = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.cancel_measure();
            }
        });
        let ui = MeasureUi { start, cancel, idle };
        ui.sync(self.measure_progress().as_deref());
        ui
    }

    /// Shows how far `layover wear` is on every Measure button.
    pub(crate) fn sync_measure(&self) {
        let progress = self.measure_progress();
        if let Some(ui) = self.hacks_ui.borrow().as_ref() {
            ui.measure.sync(progress.as_deref());
        }
        if let Some(ui) = self.sheet_ui.borrow().as_ref() {
            ui.measure.sync(progress.as_deref());
        }
    }

    fn hacks_ui(self: &Rc<Self>) -> Rc<HacksUi> {
        if let Some(ui) = self.hacks_ui.borrow().as_ref() {
            return ui.clone();
        }
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Find a hack"));
        name(&search, "Find a hack");
        search.set_hexpand(true);
        let w = Rc::downgrade(self);
        search.connect_search_changed(move |e| {
            if let Some(d) = w.upgrade() {
                *d.hacks_query.borrow_mut() = e.text().to_string();
                d.render();
            }
        });
        let w = Rc::downgrade(self);
        search.connect_stop_search(move |e| {
            e.set_text("");
            if let Some(d) = w.upgrade() {
                GtkWindowExt::set_focus(&d.window, None::<&gtk::Widget>);
            }
        });
        bar.append(&search);
        let seg = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        seg.add_css_class("seg");
        let strips = gtk::Button::with_label("Strips");
        let rows = gtk::Button::with_label("List");
        for (b, list, what) in
            [(&strips, false, "Strips: big pictures"), (&rows, true, "List: compact rows")]
        {
            name(b, what);
            b.set_focus_on_click(false);
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade() {
                    d.hacks_rows.set(list);
                    d.render();
                }
            });
            seg.append(b);
        }
        bar.append(&seg);
        root.append(&bar);

        let chips = gtk::FlowBox::builder().accessible_role(gtk::AccessibleRole::Group).build();
        name(&chips, "Show");
        chips.set_selection_mode(gtk::SelectionMode::None);
        chips.set_max_children_per_line(12);
        chips.set_row_spacing(5);
        chips.set_column_spacing(5);
        chips.set_homogeneous(false);
        chips.add_css_class("chips");
        let mut chip_of = Vec::new();
        let filters = [Filter::All, Filter::On, Filter::Off, Filter::Starred]
            .into_iter()
            .chain(KINDS.map(|k| Filter::Kind(k.into())));
        for f in filters {
            let b = gtk::Button::with_label("");
            b.add_css_class("chip");
            b.set_focus_on_click(false);
            let (w, picked) = (Rc::downgrade(self), f.clone());
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade() {
                    *d.hacks_filter.borrow_mut() = picked.clone();
                    d.render();
                }
            });
            let child = gtk::FlowBoxChild::builder()
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            // The button is the stop, not the cell around it.
            child.set_focusable(false);
            child.set_child(Some(&b));
            chips.insert(&child, -1);
            chip_of.push((f, b, child));
        }
        root.append(&chips);

        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let count = label("", &["dim", "count"]);
        count.set_hexpand(true);
        count.set_ellipsize(gtk::pango::EllipsizeMode::End);
        line.append(&count);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        buttons.add_css_class("actions");
        let measure = self.measure_ui("Measure", None);
        measure.start.set_tooltip_text(Some("Run the wear test on every hack against your config"));
        buttons.append(&measure.start);
        buttons.append(&measure.cancel);
        let audition = gtk::Button::with_label("Audition");
        audition.add_css_class("primary");
        audition.set_tooltip_text(Some(
            "Step through every hack on the screen and keep, leave out or star each (a)",
        ));
        let w = Rc::downgrade(self);
        audition.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.audition(None);
            }
        });
        buttons.append(&audition);
        line.append(&buttons);
        root.append(&line);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.append(&list);
        let none = label("No hack matches.", &["dim", "empty"]);
        none.set_visible(false);
        root.append(&none);

        let ui = Rc::new(HacksUi {
            root,
            search,
            chips,
            chip_of,
            count,
            strips,
            rows,
            list,
            none,
            items: RefCell::default(),
            built: RefCell::default(),
            measure,
        });
        *self.hacks_ui.borrow_mut() = Some(ui.clone());
        ui
    }

    /// Brings the gallery up to date. Its cards are built again only when
    /// the hacks or the layout change; everything else
    /// is set on the ones there.
    fn fill_gallery(self: &Rc<Self>, ui: &HacksUi, s: &Snapshot) {
        let rows = self.hacks_rows.get();
        set_picked(&ui.strips, !rows);
        set_picked(&ui.rows, rows);

        let filter = self.hacks_filter.borrow().clone();
        let on = s.hacks.iter().filter(|h| h.weight != Weight::Never).count();
        let starred = s.hacks.iter().filter(|h| h.weight == Weight::Often).count();
        for (f, b, child) in &ui.chip_of {
            let text = match f {
                Filter::All => format!("All {}", s.hacks.len()),
                Filter::On => format!("In rotation {on}"),
                Filter::Off => format!("Off {}", s.hacks.len() - on),
                Filter::Starred => format!("Starred {starred}"),
                Filter::Kind(k) => {
                    child.set_visible(s.hacks.iter().any(|h| &h.kind == k));
                    k.clone()
                }
            };
            if b.label().as_deref() != Some(text.as_str()) {
                b.set_label(&text);
            }
            set_picked(b, f == &filter);
        }
        ui.chips.set_visible(!s.hacks.is_empty());
        let mut count = format!("{on} of {} in rotation", s.hacks.len());
        if starred > 0 {
            count.push_str(&format!(" \u{b7} {starred} starred"));
        }
        set_text(&ui.count, &count);

        let ids: Vec<(&str, &str, &str)> =
            s.hacks.iter().map(|h| (h.id.as_str(), h.name.as_str(), h.kind.as_str())).collect();
        let built = format!("{rows}|{}|{ids:?}", self.picture_width());
        if *ui.built.borrow() != built {
            *ui.built.borrow_mut() = built;
            clear(&ui.list);
            let items: Vec<Item> = s
                .hacks
                .iter()
                .map(|h| if rows { self.hack_row(h) } else { self.hack_card(h) })
                .collect();
            for i in &items {
                ui.list.append(&i.root);
            }
            *ui.items.borrow_mut() = items;
        }

        let query = self.hacks_query.borrow().trim().to_lowercase();
        let shows = |h: &HackView| {
            filter.keeps(h) && (query.is_empty() || h.name.to_lowercase().contains(&query))
        };
        let items = ui.items.borrow();
        let focus = GtkWindowExt::focus(&self.window);
        let mut lost = None;
        for (i, (item, h)) in items.iter().zip(&s.hacks).enumerate() {
            self.sync_item(item, s, h);
            let show = shows(h);
            if !show && focus.as_ref().is_some_and(|f| f.is_ancestor(&item.root)) {
                lost = Some(i);
            }
            item.root.set_visible(show);
        }
        ui.none.set_visible(!s.hacks.is_empty() && !s.hacks.iter().any(shows));
        // The card in focus left the list: the next one takes over.
        if let Some(i) = lost
            && let Some(next) = items[i..]
                .iter()
                .chain(items[..i].iter().rev())
                .find(|item| item.root.get_visible())
        {
            next.open.grab_focus();
        }
    }

    /// Shows `h` as it is now on its card or row.
    fn sync_item(&self, item: &Item, s: &Snapshot, h: &HackView) {
        let weight = self.weight_shown(h);
        if weight == Weight::Never {
            item.root.add_css_class("out");
        } else {
            item.root.remove_css_class("out");
        }
        let starred = weight == Weight::Often;
        // Setting what is already so emits nothing, and the handlers ask
        // only for a weight the hack doesn't have.
        item.star.set_active(starred);
        // Text, not the themed icon: that one draws an empty star at a third
        // of its color.
        if let Some(l) = item.star.child().and_downcast::<gtk::Label>() {
            set_text(&l, if starred { "\u{2605}" } else { "\u{2606}" });
        }
        item.star.set_tooltip_text(Some(if starred {
            "Starred: comes up twice a round"
        } else {
            "Star: twice a round"
        }));
        item.switch.set_active(weight != Weight::Never);
        for w in [item.star.upcast_ref::<gtk::Widget>(), item.switch.upcast_ref()] {
            w.set_sensitive(self.online.get());
        }
        let badge = badge_of(s, h);
        item.badge.set_visible(badge.is_some());
        set_text(&item.badge, badge.unwrap_or_default());
        set_text(&item.sub, &kind_label(h));
        let verdict = self.verdict(h);
        item.mark.set_visible(verdict.is_some());
        if let Some(v) = verdict {
            set_text(&item.mark, v.text());
            item.mark.set_tooltip_text((v == Verdict::Stale).then_some(v.text()));
            item.mark.set_css_classes(&["verdict", v.class()]);
        }
        let mut said = format!("{}, {}", h.name, kind_label(h));
        for more in [verdict.map(Verdict::text), badge].into_iter().flatten() {
            said.push_str(&format!(", {}", more.to_lowercase()));
        }
        name(&item.open, &said);
    }

    fn verdict(&self, h: &HackView) -> Option<Verdict> {
        let wear = self.wear.borrow();
        Some(Verdict::of(wear.as_ref()?.row(&h.id)?, h))
    }

    /// The weight the controls show: the one just asked for while the
    /// daemon answers, else the hack's own.
    fn weight_shown(&self, h: &HackView) -> Weight {
        self.pending.borrow().get(&h.id).map(|(_, w)| *w).unwrap_or(h.weight)
    }

    fn weight_of(&self, id: &str) -> Option<Weight> {
        let snap = self.snap.borrow();
        snap.as_ref()?.hacks.iter().find(|h| h.id == id).map(|h| self.weight_shown(h))
    }

    /// Asks for `weight`. The controls show it at once and go back to what
    /// the hack really has when the daemon refuses.
    pub(crate) fn set_weight(self: &Rc<Self>, id: &str, weight: Weight) {
        thread_local!(static ASKED: Cell<u32> = const { Cell::new(0) });
        let n = ASKED.get() + 1;
        ASKED.set(n);
        self.pending.borrow_mut().insert(id.into(), (n, weight));
        self.sync_hack(id);
        let id = id.to_string();
        self.send_then(Request::Rotation { hack: id.clone(), weight }, move |d, ok| {
            // A later request for the same hack has the last word.
            if d.pending.borrow().get(&id).is_some_and(|(asked, _)| *asked == n) {
                d.pending.borrow_mut().remove(&id);
            }
            // The daemon's next snapshot says the same; until it comes this
            // is what it took.
            if ok
                && let Some(s) = d.snap.borrow_mut().as_mut()
                && let Some(h) = s.hacks.iter_mut().find(|h| h.id == id)
            {
                h.weight = weight;
            }
            d.sync_hack(&id);
            d.render();
        });
    }

    /// Sets one hack's controls from what it has now, wherever they show.
    fn sync_hack(&self, id: &str) {
        let Some(s) = self.snap.borrow().clone() else { return };
        let Some(h) = s.hacks.iter().find(|h| h.id == id) else { return };
        if let Some(ui) = self.hacks_ui.borrow().as_ref()
            && let Some(item) = ui.items.borrow().iter().find(|i| i.id == id)
        {
            self.sync_item(item, &s, h);
        }
        if let Some(ui) = self.sheet_ui.borrow().as_ref()
            && ui.id == id
        {
            self.sync_weights(ui, &s, h);
        }
    }

    /// The star and the switch for `h`, still to be set by `sync_item`.
    fn controls(self: &Rc<Self>, h: &HackView) -> (gtk::ToggleButton, gtk::Switch) {
        let star = gtk::ToggleButton::new();
        star.set_child(Some(&label("", &[])));
        star.add_css_class("star");
        star.set_valign(gtk::Align::Center);
        star.set_focus_on_click(false);
        name(&star, &format!("Star {}: twice a round", h.name));
        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.set_tooltip_text(Some("In the rotation"));
        name(&switch, &format!("{} in the rotation", h.name));
        let (w, id) = (Rc::downgrade(self), h.id.clone());
        star.connect_toggled(move |b| {
            let Some(d) = w.upgrade() else { return };
            let Some(has) = d.weight_of(&id) else { return };
            if b.is_active() != (has == Weight::Often) {
                d.set_weight(&id, if b.is_active() { Weight::Often } else { Weight::Sometimes });
            }
        });
        let (w, id) = (Rc::downgrade(self), h.id.clone());
        switch.connect_state_set(move |_, on| {
            if let Some(d) = w.upgrade()
                && let Some(has) = d.weight_of(&id)
                && on != (has != Weight::Never)
            {
                d.set_weight(&id, if on { Weight::Sometimes } else { Weight::Never });
            }
            glib::Propagation::Proceed
        });
        (star, switch)
    }

    fn open_sheet(self: &Rc<Self>, id: &str) {
        *self.sheet.borrow_mut() = Some(id.to_string());
        self.render();
        if let Some(ui) = self.sheet_ui.borrow().as_ref() {
            ui.back.grab_focus();
        }
    }

    /// The button around a picture that opens `h`'s sheet.
    fn opener(self: &Rc<Self>, child: &impl IsA<gtk::Widget>, h: &HackView) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("open");
        b.set_child(Some(child));
        b.set_cursor_from_name(Some("pointer"));
        b.update_property(&[gtk::accessible::Property::Description("Opens its sheet")]);
        let (d, id) = (Rc::downgrade(self), h.id.clone());
        b.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.open_sheet(&id);
            }
        });
        b
    }

    /// A card: the picture, then the name, family and verdict beside the
    /// star and the switch.
    fn hack_card(self: &Rc<Self>, h: &HackView) -> Item {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.add_css_class("card");
        root.add_css_class("hack");
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&thumbs::picture(
            &self.thumbs,
            &h.id,
            Shot::Still,
            self.picture_width(),
            Plays::Hovered,
        )));
        let badge = label("", &["badge", "frost", "on-thumb"]);
        badge.set_halign(gtk::Align::Start);
        badge.set_valign(gtk::Align::Start);
        overlay.add_overlay(&badge);
        let open = self.opener(&overlay, h);
        root.append(&open);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("hack-row");
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        let title = label(&h.name, &["hack-name"]);
        // The name opens the sheet too, for the pointer; the keyboard and
        // the screen reader have the picture's button.
        let click = gtk::GestureClick::new();
        let (d, id) = (Rc::downgrade(self), h.id.clone());
        click.connect_released(move |_, _, _, _| {
            if let Some(d) = d.upgrade() {
                d.open_sheet(&id);
            }
        });
        title.add_controller(click);
        title.set_cursor_from_name(Some("pointer"));
        text.append(&title);
        let sub = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let kind = label("", &["kind"]);
        let mark = label("", &[]);
        sub.append(&kind);
        sub.append(&mark);
        text.append(&sub);
        row.append(&text);
        let (star, switch) = self.controls(h);
        row.append(&star);
        row.append(&switch);
        root.append(&row);
        Item { id: h.id.clone(), root, open, badge, sub: kind, mark, star, switch }
    }

    /// A compact row: all of it but the star and the switch opens the sheet.
    fn hack_row(self: &Rc<Self>, h: &HackView) -> Item {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        root.add_css_class("hack-line");
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let pic = thumbs::picture(&self.thumbs, &h.id, Shot::Still, 120.0, Plays::Hovered);
        pic.set_width_request(120);
        pic.set_hexpand(false);
        inner.append(&pic);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let title = label(&h.name, &["hack-name"]);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.append(&title);
        let sub = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let kind = label("", &["kind"]);
        let mark = label("", &[]);
        mark.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let badge = label("", &["showing"]);
        sub.append(&kind);
        sub.append(&mark);
        sub.append(&badge);
        text.append(&sub);
        inner.append(&text);
        let open = self.opener(&inner, h);
        open.set_hexpand(true);
        root.append(&open);
        let (star, switch) = self.controls(h);
        root.append(&star);
        root.append(&switch);
        Item { id: h.id.clone(), root, open, badge, sub: kind, mark, star, switch }
    }

    /// Opens the sheet of hack `i`, or brings the open one up to date.
    fn render_sheet(self: &Rc<Self>, s: &Snapshot, i: usize) {
        let h = &s.hacks[i];
        let open = self.sheet_ui.borrow().clone();
        let ui = match open {
            Some(ui) if ui.id == h.id && ui.width == self.picture_width() => ui,
            _ => {
                let ui = Rc::new(self.build_sheet(h));
                *self.sheet_ui.borrow_mut() = Some(ui.clone());
                ui
            }
        };
        if self.content.first_child().as_ref() != Some(ui.root.upcast_ref()) {
            clear(&self.content);
            self.content.append(&ui.root);
        }
        set_text(&ui.at, &format!("{} of {}", i + 1, s.hacks.len()));
        ui.showing.set_visible(s.hack.as_deref() == Some(h.name.as_str()));
        self.sync_weights(&ui, s, h);
        self.fill_wear(&ui, h);
    }

    /// A button that steps to the sheet `step` hacks away.
    fn stepper(self: &Rc<Self>, text: &str, what: &str, step: isize) -> gtk::Button {
        let b = gtk::Button::with_label(text);
        b.set_tooltip_text(Some(what));
        name(&b, what);
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.step_sheet(step);
            }
        });
        b
    }

    fn step_sheet(self: &Rc<Self>, step: isize) {
        let Some(id) = self.sheet.borrow().clone() else { return };
        let to = {
            let snap = self.snap.borrow();
            let Some(hacks) = snap.as_ref().map(|s| &s.hacks).filter(|h| !h.is_empty()) else {
                return;
            };
            let i = hacks.iter().position(|h| h.id == id).unwrap_or(0) as isize;
            hacks[(i + step).rem_euclid(hacks.len() as isize) as usize].id.clone()
        };
        self.open_sheet(&to);
    }

    fn build_sheet(self: &Rc<Self>, h: &HackView) -> SheetUi {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.add_css_class("actions");
        let back = gtk::Button::with_label("\u{2039} All hacks");
        name(&back, "All hacks");
        let w = Rc::downgrade(self);
        back.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.close_sheet();
            }
        });
        top.append(&back);
        let at = label("", &["dim", "count"]);
        at.set_hexpand(true);
        at.set_xalign(1.0);
        top.append(&at);
        top.append(&self.stepper("\u{2039}", "Previous hack", -1));
        top.append(&self.stepper("\u{203a}", "Next hack", 1));
        root.append(&top);

        let width = self.picture_width() + 12.0;
        let pic = thumbs::picture(&self.thumbs, &h.id, Shot::Still, width, Plays::Always);
        pic.add_css_class("big-thumb");
        pic.set_alternative_text(Some(&format!("{} playing", h.name)));
        root.append(&pic);

        let head = gtk::Box::new(gtk::Orientation::Vertical, 3);
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        title.append(&label(&h.name, &["sheet-name"]));
        let kind = label(&kind_label(h), &["kind"]);
        kind.set_valign(gtk::Align::Baseline);
        title.append(&kind);
        let showing = label("ON SCREEN", &["showing"]);
        title.append(&showing);
        head.append(&title);
        head.append(&wrapped(&h.about, &["reason"]));
        if !h.credit.is_empty() {
            head.append(&wrapped(&h.credit, &["about"]));
        }
        root.append(&head);

        let stills = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        stills.set_homogeneous(true);
        let half = (width - 8.0) / 2.0;
        for (shot, caption) in [(Shot::Early, "at 0:30"), (Shot::Still, "at 2:30")] {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 3);
            let p = thumbs::picture(&self.thumbs, &h.id, shot, half, Plays::Never);
            p.set_alternative_text(Some(&format!("{} {caption}", h.name)));
            b.append(&p);
            b.append(&label(caption, &["kind"]));
            stills.append(&b);
        }
        root.append(&stills);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("card");
        card.append(&label("IN THE ROTATION", &["t-label"]));
        let seg = gtk::Box::builder()
            .accessible_role(gtk::AccessibleRole::Group)
            .spacing(3)
            .homogeneous(true)
            .css_classes(["seg", "wide"])
            .build();
        name(&seg, "In the rotation");
        let mut weights = Vec::new();
        for (weight, text) in
            [(Weight::Never, "Never"), (Weight::Sometimes, "Sometimes"), (Weight::Often, "Often")]
        {
            let b = gtk::Button::with_label(text);
            b.set_focus_on_click(false);
            let (w, id) = (Rc::downgrade(self), h.id.clone());
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade()
                    && d.weight_of(&id).is_some_and(|has| has != weight)
                {
                    d.set_weight(&id, weight);
                }
            });
            seg.append(&b);
            weights.push((weight, b));
        }
        card.append(&seg);
        let odds = wrapped("", &["reason"]);
        card.append(&odds);

        // Both rows are buttons: the first is the wide one.
        let first = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        first.add_css_class("actions");
        let audition = gtk::Button::with_label("Audition from here");
        audition.add_css_class("primary");
        audition.set_hexpand(true);
        audition.set_tooltip_text(Some("Step through every hack on the screen from this one (a)"));
        let (w, id) = (Rc::downgrade(self), h.id.clone());
        audition.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.audition(Some(id.clone()));
            }
        });
        first.append(&audition);
        card.append(&first);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        buttons.add_css_class("actions");
        let preview = gtk::Button::with_label("Preview 20s");
        preview.set_tooltip_text(Some("Close the drawer and show this hack for 20 seconds (p)"));
        let (w, id) = (Rc::downgrade(self), h.id.clone());
        preview.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.preview(&id);
            }
        });
        buttons.append(&preview);
        let pin = gtk::Button::with_label("");
        pin.set_tooltip_text(Some("Start the next run of the saver with this hack"));
        let (w, id) = (Rc::downgrade(self), h.id.clone());
        pin.connect_clicked(move |_| {
            if let Some(d) = w.upgrade() {
                d.send(Request::Next { hack: Some(id.clone()) });
            }
        });
        buttons.append(&pin);
        card.append(&buttons);
        root.append(&card);

        let outer = gtk::Box::new(gtk::Orientation::Vertical, 7);
        outer.add_css_class("card");
        let wear = gtk::Box::new(gtk::Orientation::Vertical, 7);
        outer.append(&wear);
        let measure = self.measure_ui("Measure this hack", Some(&h.id));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("actions");
        row.append(&measure.start);
        row.append(&measure.cancel);
        outer.append(&row);
        root.append(&outer);

        SheetUi {
            id: h.id.clone(),
            width: self.picture_width(),
            root,
            back,
            at,
            showing,
            weights,
            odds,
            pin,
            wear,
            worn: RefCell::default(),
            measure,
        }
    }

    /// The sheet's weight buttons, odds and Play it next time.
    fn sync_weights(&self, ui: &SheetUi, s: &Snapshot, h: &HackView) {
        let online = self.online.get();
        let shown = self.weight_shown(h);
        for (weight, b) in &ui.weights {
            set_picked(b, *weight == shown);
            for w in [Weight::Never, Weight::Sometimes, Weight::Often] {
                b.remove_css_class(w.as_str());
            }
            if *weight == shown {
                b.add_css_class(weight.as_str());
            }
            b.set_sensitive(online);
        }
        set_text(&ui.odds, &odds(s, h));
        let next = s.up_next.first() == Some(&h.id);
        ui.pin.set_label(if next { "Plays next" } else { "Play it next time" });
        ui.pin.set_sensitive(online && !next);
    }

    fn close_sheet(self: &Rc<Self>) {
        let from = self.sheet.replace(None);
        self.render();
        // Back where it was opened from, also for the scroll.
        if let Some(ui) = self.hacks_ui.borrow().as_ref()
            && let Some(item) = ui.items.borrow().iter().find(|i| Some(&i.id) == from.as_ref())
        {
            item.open.grab_focus();
        }
    }

    /// Escape and the arrows on a sheet. True when the key was used.
    pub(crate) fn sheet_key(self: &Rc<Self>, key: gtk::gdk::Key) -> bool {
        let Some(id) = self.sheet.borrow().clone() else { return false };
        match key {
            gtk::gdk::Key::Escape | gtk::gdk::Key::BackSpace => self.close_sheet(),
            gtk::gdk::Key::Left => self.step_sheet(-1),
            gtk::gdk::Key::Right => self.step_sheet(1),
            gtk::gdk::Key::p => self.preview(&id),
            gtk::gdk::Key::a => self.audition(Some(id)),
            _ => return false,
        }
        true
    }

    /// The numbers of the last wear test, drawn again when they change.
    fn fill_wear(self: &Rc<Self>, ui: &SheetUi, h: &HackView) {
        let wear = self.wear.borrow().clone();
        let row = wear.as_ref().and_then(|w| w.row(&h.id)).cloned();
        let care = self.cfg.borrow().care.clone();
        let verdict = row.as_ref().map(|r| Verdict::of(r, h));
        let worn =
            format!("{row:?}|{verdict:?}|{care:?}|{:?}", wear.as_ref().map(|w| w.measured_at));
        if *ui.worn.borrow() == worn {
            return;
        }
        *ui.worn.borrow_mut() = worn;
        let card = &ui.wear;
        clear(card);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let t = label("RULE ONE", &["t-label"]);
        t.set_hexpand(true);
        head.append(&t);
        if let Some(v) = verdict {
            head.append(&label(v.text(), &["verdict", v.class()]));
        }
        card.append(&head);
        match &row {
            Some(r) => {
                // Rows from before each had its own say the file's.
                let file = wear.as_ref().map(|w| (w.measured_at, w.minutes)).unwrap_or((0, 60));
                let (at, minutes) =
                    if r.measured_at > 0 { (r.measured_at, r.minutes) } else { file };
                card.append(&wrapped(
                    &format!(
                        "{} on a 256\u{d7}72 canvas \u{b7} measured {}",
                        span(minutes),
                        crate::drawer::local_time(at)
                    ),
                    &["dim", "small"],
                ));
                if verdict == Some(Verdict::Stale) {
                    card.append(&wrapped(
                        "The hack, the care pass or your budget changed since, so these numbers no longer say whether it passes.",
                        &["dim", "small"],
                    ));
                }
                let dwell_budget = care.max_dwell.0.as_secs_f32();
                for (name, v, budget, text) in [
                    (
                        "Average",
                        r.average,
                        care.max_average,
                        format!("{} / {}", pct(r.average), pct(care.max_average)),
                    ),
                    (
                        "Longest dwell",
                        r.max_dwell_secs as f32,
                        dwell_budget,
                        format!("{}s / {}s", r.max_dwell_secs, dwell_budget as u32),
                    ),
                    (
                        "Hottest area",
                        r.hot_spot,
                        care.max_hot_spot,
                        format!("{} / {}", pct(r.hot_spot), pct(care.max_hot_spot)),
                    ),
                    (
                        "Peak drive",
                        r.peak,
                        care.max_drive,
                        format!("{} / {}", pct(r.peak), pct(care.max_drive)),
                    ),
                ] {
                    card.append(&meter(name, v / budget.max(1e-6), &text));
                }
                card.append(&meter(
                    "R \u{b7} G \u{b7} B",
                    r.share.iter().cloned().fold(0.0, f32::max) / 0.4,
                    &format!(
                        "{:.0}\u{b7}{:.0}\u{b7}{:.0}",
                        r.share[0] * 100.0,
                        r.share[1] * 100.0,
                        r.share[2] * 100.0
                    ),
                ));
                for f in &r.failures {
                    card.append(&wrapped(f, &["why"]));
                }
                let heat = paths::heat_map(&h.id);
                if heat.exists() {
                    let p = gtk::Picture::new();
                    p.set_content_fit(gtk::ContentFit::Fill);
                    p.set_can_shrink(true);
                    let width = self.picture_width();
                    p.set_size_request(-1, (width * 72.0 / 256.0).round() as i32);
                    p.add_css_class("thumb");
                    p.set_alternative_text(Some("Where the light lands over the run"));
                    let weak = p.downgrade();
                    glib::spawn_future_local(async move {
                        if let Some(t) = thumbs::decode(heat).await
                            && let Some(p) = weak.upgrade()
                        {
                            p.set_paintable(Some(&t));
                        }
                    });
                    card.append(&p);
                    card.append(&wrapped(
                        "Where the light lands over the run. Even is good.",
                        &["dim", "small"],
                    ));
                }
            }
            None => card.append(&wrapped(
                "Not measured yet. The build tests every hack against the shipped budget; Measure tests it against yours.",
                &["dim", "small"],
            )),
        }
    }
}

/// How often `h` comes up, in a sentence.
fn odds(s: &Snapshot, h: &HackView) -> String {
    let on = s.hacks.iter().filter(|x| x.weight != Weight::Never).count();
    let starred = s.hacks.iter().filter(|x| x.weight == Weight::Often).count();
    let turns = if on >= 3 { on + starred } else { on };
    match h.weight {
        Weight::Never => "Out of the rotation. Preview and Audition still show it.".into(),
        Weight::Sometimes => format!("Once a round of {turns} turns."),
        Weight::Often if on < 3 => {
            "Starred, but with fewer than three hacks in the rotation a star changes nothing."
                .into()
        }
        Weight::Often => format!("Twice a round of {turns} turns, half a round apart."),
    }
}

fn pct(v: f32) -> String {
    format!("{:.1}%", v * 100.0)
}

fn span(minutes: u32) -> String {
    if minutes.is_multiple_of(60) { format!("{}h", minutes / 60) } else { format!("{minutes}m") }
}

/// A row: name, a bar of how much of its budget a value uses, the numbers.
fn meter(name: &str, used: f32, text: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("meter-row");
    let n = label(name, &["meter-name"]);
    n.set_width_chars(13);
    row.append(&n);
    let bar = gtk::LevelBar::for_interval(0.0, 1.0);
    bar.add_css_class("meter");
    bar.add_css_class("go");
    bar.set_value(used.clamp(0.0, 1.0) as f64);
    bar.set_hexpand(true);
    bar.set_valign(gtk::Align::Center);
    bar.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_LOW));
    bar.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_HIGH));
    bar.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_FULL));
    if used > 1.0 {
        bar.add_css_class("over");
    }
    bar.update_property(&[
        gtk::accessible::Property::Label(name),
        gtk::accessible::Property::ValueText(text),
    ]);
    row.append(&bar);
    let v = label(text, &["meter-value"]);
    v.set_xalign(1.0);
    v.set_width_chars(13);
    row.append(&v);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hack(id: &str, weight: Weight, key: &str) -> HackView {
        HackView {
            id: id.into(),
            name: id.to_uppercase(),
            about: "About it.".into(),
            credit: String::new(),
            weight,
            kind: "Lines".into(),
            wear_key: key.into(),
        }
    }

    #[test]
    fn a_verdict_on_something_else_is_stale() {
        let row = |key: &str, failures: &[&str]| WearRow {
            key: key.into(),
            failures: failures.iter().map(|f| f.to_string()).collect(),
            ..Default::default()
        };
        let now = hack("a", Weight::Sometimes, "k2");
        assert_eq!(Verdict::of(&row("k2", &[]), &now), Verdict::Passes);
        assert_eq!(Verdict::of(&row("k2", &["too bright"]), &now), Verdict::Fails);
        assert_eq!(Verdict::of(&row("k1", &[]), &now), Verdict::Stale);
        assert_eq!(Verdict::of(&row("", &[]), &now), Verdict::Stale, "a row from before keys");
        let old_daemon = hack("a", Weight::Sometimes, "");
        assert_eq!(Verdict::of(&row("k1", &[]), &old_daemon), Verdict::Passes);
        assert_eq!(Verdict::of(&row("", &["dwell"]), &old_daemon), Verdict::Fails);
    }
}
