//! The History tab's strip: today from midnight, each stretch in its
//! state's color, and a mark at now.

use gtk::glib;
use gtk::graphene::Rect;
use gtk::gsk::RoundedRect;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use layover_core::board::Day;
use std::cell::RefCell;

const HEIGHT: i32 = 22;
/// The outline of a dark stretch.
const EDGE: f32 = 1.5;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct DayStrip {
        pub day: RefCell<Day>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DayStrip {
        const NAME: &'static str = "LoDayStrip";
        type Type = super::DayStrip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for DayStrip {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for DayStrip {
        fn measure(&self, o: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match o {
                gtk::Orientation::Horizontal => (120, 360, -1, -1),
                _ => (HEIGHT, HEIGHT, -1, -1),
            }
        }

        fn snapshot(&self, snap: &gtk::Snapshot) {
            let w = self.obj();
            let (width, height) = (w.width() as f32, w.height() as f32);
            let color = |state: &str| {
                let mut c = w.first_child();
                while let Some(child) = c {
                    if child.has_css_class(state) {
                        return child.color();
                    }
                    c = child.next_sibling();
                }
                w.color()
            };
            let whole = RoundedRect::from_rect(Rect::new(0.0, 0.0, width, height), 5.0);
            snap.push_rounded_clip(&whole);
            snap.append_color(&color("day-none"), &Rect::new(0.0, 0.0, width, height));
            let day = self.day.borrow();
            for s in &day.spans {
                let x = s.from * width;
                let span = ((s.to - s.from) * width).max(1.0);
                let rect = Rect::new(x, 0.0, span, height);
                snap.append_color(&color(&format!("day-{}", s.state)), &rect);
                if s.state == "dark" && span > 2.0 * EDGE {
                    // Dark is the panel's own dark: an outline sets it apart.
                    let edge = color("day-edge");
                    snap.append_border(
                        &RoundedRect::from_rect(rect, 0.0),
                        &[EDGE; 4],
                        &[edge, edge, edge, edge],
                    );
                }
            }
            if day.now > 0.0 {
                let x = (day.now * width).min(width - 2.0);
                snap.append_color(&color("day-now"), &Rect::new(x, 0.0, 2.0, height));
            }
            snap.pop();
        }
    }
}

glib::wrapper! {
    pub struct DayStrip(ObjectSubclass<imp::DayStrip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl DayStrip {
    pub fn new(day: &Day) -> DayStrip {
        let d: DayStrip = glib::Object::new();
        // Hidden children carry each state's color from the stylesheet.
        for class in
            ["day-none", "day-armed", "day-held", "day-saver", "day-dark", "day-edge", "day-now"]
        {
            let probe = gtk::Label::new(None);
            probe.add_css_class(class);
            probe.set_visible(false);
            probe.set_parent(&d);
        }
        d.update_property(&[
            gtk::accessible::Property::Label("Today"),
            gtk::accessible::Property::Description(&describe(day)),
        ]);
        *d.imp().day.borrow_mut() = day.clone();
        d.set_size_request(-1, HEIGHT);
        d
    }
}

/// The strip in words, for a screen reader: each stretch with its times.
fn describe(day: &Day) -> String {
    let at = |share: f32| {
        let m = (share.clamp(0.0, 1.0) * 1440.0).round() as u32;
        format!("{:02}:{:02}", m / 60, m % 60)
    };
    if day.spans.is_empty() {
        return "Nothing recorded yet.".into();
    }
    let each: Vec<String> =
        day.spans.iter().map(|s| format!("{} {} to {}", s.state, at(s.from), at(s.to))).collect();
    format!("{}.", each.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use layover_core::board::DaySpan;

    #[test]
    fn the_day_in_words() {
        let day = Day {
            spans: vec![
                DaySpan { from: 0.0, to: 0.25, state: "dark".into() },
                DaySpan { from: 0.25, to: 0.5, state: "armed".into() },
            ],
            now: 0.5,
            ..Default::default()
        };
        assert_eq!(describe(&day), "dark 00:00 to 06:00, armed 06:00 to 12:00.");
        assert_eq!(describe(&Day::default()), "Nothing recorded yet.");
    }
}
