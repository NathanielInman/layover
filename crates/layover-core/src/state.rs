//! The idle line as a pure state machine: events in, effects out.
//!
//! The daemon turns Wayland idle notifications, socket commands and child
//! exits into [`Event`]s, gathers the holds when a station is reached, and
//! carries out the [`Effect`]s. Every rule about what happens when lives here
//! with a test; the daemon only does I/O.

use crate::board::{
    self, Day, DaySpan, HackView, HistoryView, HoldView, LooseView, Rail, Snapshot, StationView,
};
use crate::config::{AudioHold, Config, LampLevels, Level, LockAt};
use crate::holds::HoldSnapshot;
use crate::lamp::Lamp;
use crate::span::{Span, format_duration};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

/// A point on the idle line. `LockedDark` is the short timeout that turns the
/// screens off while a lock screen sits still.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Station {
    Saver,
    Lock,
    Dark,
    LockedDark,
}

impl Station {
    fn name(self) -> &'static str {
        match self {
            Station::Saver => "The saver",
            Station::Lock => "The lock",
            Station::Dark | Station::LockedDark => "Screens off",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// An idle timeout passed. `holds` and `locked` are read at that moment.
    Reached { station: Station, holds: HoldSnapshot, locked: bool },
    /// A held station is due another look, with fresh holds.
    Retry { holds: HoldSnapshot, locked: bool },
    /// Input came back.
    Resumed,
    /// The saver process ended on its own (input dismissed it, or it failed).
    SaverExited,
    /// The lock came up: its program is running, or the compositor says the
    /// session is locked.
    LockConfirmed,
    /// The lock command failed, or the lock crashed, and why.
    LockFailed { why: String },
    /// Whether the session is locked, read away from a station.
    LockSeen { locked: bool },
    /// Something else asked for the lock (`loginctl lock-session`).
    LockAsked,
    /// The machine is about to sleep.
    Sleep,
    /// Every output was off when the daemon started.
    FoundDark,
    /// An output appeared, or one refused to change its power.
    OutputAdded,
    /// `layover hold`: hold the line for this many seconds.
    Hold { secs: u64 },
    /// `layover hold +15m` or `-15m`: lengthen or shorten your hold; one
    /// that reaches zero is released.
    Extend { secs: i64 },
    /// Nobody has touched the desk since `since` (the daemon's idle probe).
    Idle { since: u64 },
    /// What holds the line now, read while a drawer is open.
    Holds { holds: HoldSnapshot },
    /// Audition started or ended: while it runs it holds the line.
    Audition { on: bool },
    /// `layover release`: end a manual hold.
    Release,
    /// `layover now`: start the saver now.
    Now,
    /// `layover stop`: stop the saver.
    Stop,
    /// The line changed whether the saver should draw cheap, and why.
    Cheap { why: Option<String> },
    /// Time passed; the daemon sends one every few seconds.
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    StartSaver,
    StopSaver,
    Lock,
    ScreensOff,
    ScreensOn,
    /// Send a [`Event::Retry`] after this many seconds (replaces any earlier
    /// request).
    Retry {
        after: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Active,
    Saver,
    Dark,
}

/// How often a held station is checked again.
pub const RETRY_SECS: u64 = 60;

/// How far back the day's strip keeps the lamp's changes.
const TWO_DAYS: u64 = 2 * 86_400;

/// The lamp counts down to the saver over its last this many seconds.
pub const COUNTDOWN: u64 = 5 * 60;

/// The longest hold: anything longer is this long.
pub const MAX_HOLD: u64 = 30 * 86_400;

/// A saver that ran this long was working; one that ends sooner, again and
/// again, is failing.
const STEADY: u64 = 60;

/// After this many short runs in a row the lamp says the saver is failing.
const SAVER_FAILS: u32 = 3;

/// An output that came back while the screens are off gets this long to
/// settle before it is turned off again.
const SETTLE: u64 = 3;

/// How many times one dark turns outputs off again: a panel that wakes
/// itself over and over must not be toggled all night.
const REASSERTS: u32 = 5;

/// Seconds before trying again after the nth failure in a row.
fn backoff(n: u32) -> u64 {
    match n {
        0 | 1 => 5,
        2 => 15,
        3 => 30,
        _ => RETRY_SECS,
    }
}

/// How many transitions the history keeps.
pub const HISTORY: usize = 50;

/// One transition for the drawer's History tab: what happened and why, at
/// a time on the daemon's monotonic clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub at: u64,
    pub what: String,
    pub why: String,
    /// The hacks a saver run showed.
    pub hacks: Vec<String>,
}

#[derive(Clone, Debug)]
struct Rules {
    lock: LockAt,
    audio: AudioHold,
    mic: bool,
    inhibitors: bool,
    hold_on_air: bool,
    hold_meeting: bool,
    lock_before_sleep: bool,
    locked_dark: Option<u64>,
    saver_span: Span,
    dark_span: Span,
    locked_dark_span: Span,
    summary: String,
    loose: Vec<String>,
    /// `line.saver` is off: the saver never comes.
    saver_off: bool,
    /// `line.dark` or `line.locked_dark` is off: the screens may never rest.
    dark_off: bool,
    /// Something besides those is looser than shipped.
    other_loose: bool,
    levels: LampLevels,
    stations: Vec<StationView>,
    loose_views: Vec<LooseView>,
    rail: Rail,
}

#[derive(Clone, Debug)]
pub struct Model {
    rules: Rules,
    phase: Phase,
    locked: bool,
    /// The lock was asked for, with why, and has not come up yet.
    locking: Option<String>,
    lock_fails: u32,
    lock_retry_at: Option<u64>,
    /// When the running saver was started, and how many short runs in a row
    /// ended on their own.
    saver_since: Option<u64>,
    saver_fails: u32,
    /// When to turn the screens off again, and how often this dark did.
    reassert_at: Option<u64>,
    reasserts: u32,
    /// What is broken, by what it is, for the lamp and the drawer.
    troubles: BTreeMap<&'static str, String>,
    pending: BTreeSet<Station>,
    held_by: Option<String>,
    manual_until: Option<u64>,
    dark_due: Option<u64>,
    now: u64,
    history: VecDeque<Entry>,
    /// The hold last written to the history, so a retry that finds the same
    /// hold every minute writes it once.
    noted_hold: Option<String>,
    /// Set while a retry re-runs held stations: they go ahead because the
    /// hold ended, not because of the idle timeout.
    retrying: bool,
    /// Why the saver draws in cheap mode, while it does.
    cheap: Option<String>,
    /// When the last input was, while the desk is idle.
    idle_from: Option<u64>,
    /// The holds as last read.
    holds: HoldSnapshot,
    /// Audition is running.
    auditioning: bool,
    /// When the lamp's class changed, for the day's strip.
    timeline: VecDeque<(u64, &'static str)>,
}

impl Model {
    pub fn new(cfg: &Config) -> Model {
        Model {
            rules: Rules {
                lock: cfg.line.lock,
                audio: cfg.holds.audio,
                mic: cfg.holds.mic,
                inhibitors: cfg.holds.inhibitors,
                hold_on_air: cfg.feeds.hold_on_air,
                hold_meeting: cfg.feeds.hold_meeting,
                lock_before_sleep: cfg.line.lock_before_sleep,
                locked_dark: match cfg.line.locked_dark {
                    Span::After(d) => Some(d.as_secs()),
                    Span::Off => None,
                },
                saver_span: cfg.line.saver,
                dark_span: cfg.line.dark,
                locked_dark_span: cfg.line.locked_dark,
                summary: cfg.summary(),
                loose: cfg.loosened().iter().map(|l| format!("{} = {}", l.key, l.value)).collect(),
                saver_off: cfg.line.saver == Span::Off,
                dark_off: cfg.line.dark == Span::Off || cfg.line.locked_dark == Span::Off,
                other_loose: cfg.loosened().iter().any(|l| {
                    !(matches!(l.key, "line.saver" | "line.dark" | "line.locked_dark")
                        && l.value == Span::Off.to_string())
                }),
                levels: cfg.lamp.clone(),
                stations: board::stations(cfg),
                loose_views: board::loosened(cfg),
                rail: {
                    let mins = |s: Span| s.duration().map(|d| d.as_secs() / 60);
                    Rail {
                        saver: mins(cfg.line.saver),
                        lock: match cfg.line.lock {
                            LockAt::Dark => mins(cfg.line.dark),
                            LockAt::After(d) => Some(d.as_secs() / 60),
                            LockAt::Off => None,
                        },
                        dark: mins(cfg.line.dark),
                    }
                },
            },
            phase: Phase::Active,
            locked: false,
            locking: None,
            lock_fails: 0,
            lock_retry_at: None,
            saver_since: None,
            saver_fails: 0,
            reassert_at: None,
            reasserts: 0,
            troubles: BTreeMap::new(),
            pending: BTreeSet::new(),
            held_by: None,
            manual_until: None,
            dark_due: None,
            now: 0,
            history: VecDeque::new(),
            noted_hold: None,
            retrying: false,
            cheap: None,
            idle_from: None,
            holds: HoldSnapshot::default(),
            auditioning: false,
            timeline: VecDeque::from([(0, "armed")]),
        }
    }

    fn note(&mut self, what: &str, why: impl Into<String>) {
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(Entry {
            at: self.now,
            what: what.into(),
            why: why.into(),
            hacks: Vec::new(),
        });
    }

    /// A saver run ended after `secs`, having shown `hacks`: the entry that
    /// started it says how long it ran and what it showed.
    pub fn attach_run(&mut self, hacks: Vec<String>, secs: u64) {
        if let Some(e) = self.history.iter_mut().rev().find(|e| e.what == "Saver started")
            && e.hacks.is_empty()
        {
            e.why = format!("{} \u{b7} ran {}", e.why, round_minutes(secs));
            e.hacks = hacks;
        }
    }

    /// Notes the lamp's class when it changes, for the day's strip.
    fn mark(&mut self) {
        let class = self.state();
        if self.timeline.back().map(|(_, c)| *c) != Some(class) {
            self.timeline.push_back((self.now, class));
        }
        while self.timeline.len() > 2
            && self.timeline.get(1).is_some_and(|(at, _)| self.now.saturating_sub(*at) > TWO_DAYS)
        {
            self.timeline.pop_front();
        }
    }

    /// Today since local midnight, which is `midnight` on the daemon's clock
    /// (negative when the daemon started later in the day).
    pub fn day(&self, midnight: i64) -> Day {
        let day = 86_400.0;
        let share = |at: i64| ((at - midnight) as f64 / day).clamp(0.0, 1.0) as f32;
        // Whole minutes: the strip needn't redraw on every tick.
        let now = self.now / 60 * 60;
        let mut out = Day { now: share(now as i64), ..Default::default() };
        let mut mins = [0u64; 3];
        for (i, (at, class)) in self.timeline.iter().enumerate() {
            let end = self.timeline.get(i + 1).map(|(t, _)| *t).unwrap_or(now).min(now) as i64;
            let start = (*at as i64).max(midnight);
            if end <= start {
                continue;
            }
            out.spans.push(DaySpan {
                from: share(start),
                to: share(end),
                state: class.to_string(),
            });
            let m = (end - start) as u64 / 60;
            match *class {
                "saver" => mins[0] += m,
                "held" => mins[1] += m,
                "dark" => mins[2] += m,
                _ => {}
            }
        }
        [out.saver_mins, out.held_mins, out.dark_mins] = mins;
        out
    }

    /// The transitions so far, oldest first.
    pub fn history(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.history.iter()
    }

    /// The drawer's snapshot. `clock` turns a time on the monotonic clock
    /// into local time; `hack` is the one on screen, if the saver runs.
    pub fn snapshot(
        &self,
        clock: &dyn Fn(u64) -> String,
        hack: Option<String>,
        hacks: Vec<HackView>,
        up_next: Vec<String>,
        midnight: i64,
    ) -> Snapshot {
        let lamp = self.lamp();
        let state = self.state();
        let headline = match state {
            "saver" => "Saver running",
            "dark" => "Screens off",
            "held" => "Held",
            _ if !self.troubles.is_empty() => "Needs a look",
            _ => "Armed",
        };
        Snapshot {
            state: state.into(),
            headline: headline.into(),
            reason: lamp.tooltip.lines().next().unwrap_or_default().to_string(),
            summary: self.rules.summary.clone(),
            stations: self.rules.stations.clone(),
            loosened: self.rules.loose_views.clone(),
            manual_hold: self.manual_left().is_some(),
            locked: self.locked,
            hack: if self.phase == Phase::Saver { hack } else { None },
            cheap: self.cheap.clone(),
            hacks,
            history: self
                .history
                .iter()
                .rev()
                .map(|e| HistoryView {
                    time: clock(e.at),
                    what: e.what.clone(),
                    why: e.why.clone(),
                    hacks: e.hacks.clone(),
                })
                .collect(),
            idle_mins: self.idle_secs() / 60,
            rail: self.rules.rail.clone(),
            holding: self.holding(),
            hold_mins: self.manual_left().map(|s| s.div_ceil(60)),
            up_next,
            day: self.day(midnight),
            lamp,
        }
    }

    /// Seconds since the last input, while the daemon can tell.
    pub fn idle_secs(&self) -> u64 {
        self.idle_from.map(|f| self.now.saturating_sub(f)).unwrap_or(0)
    }

    /// What holds the line under the holds as last read, worded for the
    /// drawer: what each one is and which stations it stops.
    pub fn holding(&self) -> Vec<HoldView> {
        let h = &self.holds;
        let all = "Holds the saver, the lock and the dark.";
        let view =
            |what: String, effect: &str| HoldView { what, effect: effect.into(), mine: false };
        let mut out = Vec::new();
        if self.auditioning {
            out.push(view("You are auditioning hacks".into(), all));
        }
        if let Some(left) = self.manual_left() {
            out.push(HoldView {
                what: format!("Held by you, {} more", round_minutes(left)),
                effect: "Nothing on the line runs until then.".into(),
                mine: true,
            });
        }
        if self.rules.inhibitors && !h.inhibitors.is_empty() {
            out.push(view(format!("{} keeps the screen on", h.inhibitors.join(", ")), all));
        }
        if self.rules.mic && h.mic {
            out.push(view("A microphone is recording".into(), all));
        }
        if self.rules.hold_on_air && h.on_air {
            out.push(view("Logbook is on air".into(), all));
        }
        if self.rules.hold_meeting && h.meeting_soon {
            out.push(view(
                "A meeting is about to start (Timetable)".into(),
                "Holds the saver until it starts.",
            ));
        }
        if h.audio {
            match self.rules.audio {
                AudioHold::All => out.push(view(
                    "Audio is playing".into(),
                    "Holds the saver, the lock and the dark. A lock screen still goes dark.",
                )),
                AudioHold::Dark => out.push(view(
                    "Audio is playing".into(),
                    "Holds the dark only: the saver and the lock still run, and a lock screen still goes dark.",
                )),
                AudioHold::Off => {}
            }
        }
        if let Some(what) = &h.unreadable {
            out.push(view(
                format!("{what} is not answering"),
                "Holds the saver and the dark for a few minutes, in case it is busy.",
            ));
        }
        out
    }

    /// What the lamp's text carries beside the moon: the minutes left on
    /// your hold, or the minutes before the saver in its last five.
    fn lamp_count(&self) -> Option<String> {
        if self.phase != Phase::Active {
            return None;
        }
        if let Some(left) = self.manual_left() {
            return Some(round_minutes(left));
        }
        if !self.pending.is_empty() || self.locked {
            return None;
        }
        let saver = self.rules.saver_span.duration()?.as_secs();
        let idle = self.idle_from.map(|f| self.now.saturating_sub(f))?;
        let left = saver.saturating_sub(idle);
        (left > 0 && left <= COUNTDOWN).then(|| round_minutes(left))
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Why the saver should draw in cheap mode, if it should.
    pub fn cheap(&self) -> Option<&str> {
        self.cheap.as_deref()
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    /// True between asking for the lock and hearing how that went.
    pub fn locking(&self) -> bool {
        self.locking.is_some()
    }

    /// Something is broken (`Some`) or works again (`None`): the lamp turns
    /// amber and its tooltip says so first.
    pub fn set_trouble(&mut self, what: &'static str, why: Option<String>) {
        match why {
            Some(w) => {
                self.troubles.insert(what, w);
            }
            None => {
                self.troubles.remove(what);
            }
        }
    }

    /// Nobody is at the desk, as far as the idle probe knows.
    fn away(&self) -> bool {
        self.idle_from.is_some() || self.phase == Phase::Dark
    }

    /// True while a station waits on a hold.
    pub fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Apply one event at `now` (seconds on a monotonic clock).
    pub fn step(&mut self, now: u64, event: Event) -> Vec<Effect> {
        self.now = now;
        let mut out = Vec::new();
        match event {
            Event::Reached { station, holds, locked } => {
                self.saw_lock(locked, &mut out);
                if self.idle_from.is_none() {
                    let after = match station {
                        Station::Saver => self.rules.saver_span.duration(),
                        Station::Dark => self.rules.dark_span.duration(),
                        _ => None,
                    };
                    self.idle_from = after.map(|d| now.saturating_sub(d.as_secs()));
                }
                self.holds = holds.clone();
                self.pending.remove(&station);
                self.reach(station, &holds, &mut out);
            }
            Event::Retry { holds, locked } => {
                self.saw_lock(locked, &mut out);
                self.holds = holds.clone();
                let was = std::mem::take(&mut self.pending);
                self.held_by = None;
                self.retrying = true;
                // Latest station first: when the dark may go ahead, the
                // saver it would replace never starts.
                for st in [Station::LockedDark, Station::Dark, Station::Lock, Station::Saver] {
                    if was.contains(&st) {
                        self.reach(st, &holds, &mut out);
                    }
                }
                self.retrying = false;
            }
            Event::Resumed => {
                self.idle_from = None;
                self.pending.clear();
                self.held_by = None;
                self.noted_hold = None;
                self.dark_due = None;
                self.lock_retry_at = None;
                self.reassert_at = None;
                self.saver_fails = 0;
                self.saver_since = None;
                match self.phase {
                    Phase::Saver => {
                        out.push(Effect::StopSaver);
                        self.note("Saver dismissed", "input came back");
                    }
                    Phase::Dark => {
                        out.push(Effect::ScreensOn);
                        self.note("Screens on", "input came back");
                    }
                    Phase::Active => {}
                }
                self.phase = Phase::Active;
            }
            Event::SaverExited => {
                if self.phase == Phase::Saver {
                    self.phase = Phase::Active;
                    let ran = self.saver_since.take().map_or(0, |s| now.saturating_sub(s));
                    if self.idle_from.is_some() && !self.locked {
                        // Nobody dismissed it: input would have resumed the
                        // desk within a moment, which cancels this.
                        self.saver_fails = if ran >= STEADY { 1 } else { self.saver_fails + 1 };
                        let after = backoff(self.saver_fails);
                        if self.saver_fails <= SAVER_FAILS {
                            self.note(
                                "Saver ended",
                                format!("it exited on its own; starting it again in {after}s"),
                            );
                        }
                        if self.saver_fails >= SAVER_FAILS {
                            self.set_trouble(
                                "saver",
                                Some("The saver keeps failing to run (see the daemon log).".into()),
                            );
                        }
                        self.pending.insert(Station::Saver);
                        out.push(Effect::Retry { after });
                    } else {
                        self.note("Saver ended", "it exited on its own");
                    }
                }
            }
            Event::LockConfirmed => self.lock_up(&mut out),
            Event::LockFailed { why } => {
                if self.locking.take().is_some() || self.locked {
                    self.locked = false;
                    self.dark_due = None;
                    self.lock_fails += 1;
                    if self.lock_fails == 1 {
                        self.note("Lock failed", why.clone());
                    }
                    self.set_trouble(
                        "lock",
                        Some(format!("The lock failed, so the session may be open: {why}.")),
                    );
                    if self.away() {
                        self.lock_retry_at = Some(now + backoff(self.lock_fails));
                    }
                }
            }
            Event::LockSeen { locked } => {
                self.saw_lock(locked, &mut out);
                if !self.locked {
                    self.dark_due = None;
                }
            }
            Event::LockAsked => self.ask_lock("logind asked".into(), &mut out),
            Event::Sleep => {
                if self.rules.lock_before_sleep && self.rules.lock != LockAt::Off {
                    self.ask_lock("the machine is going to sleep".into(), &mut out);
                }
            }
            Event::FoundDark => {
                if self.phase == Phase::Active {
                    self.phase = Phase::Dark;
                    self.note("Screens off", "they were off when Layover started");
                }
            }
            Event::OutputAdded => {
                if self.phase == Phase::Dark {
                    self.reassert_at = Some(now + SETTLE);
                }
            }
            Event::Hold { secs } => {
                let secs = secs.min(MAX_HOLD);
                self.manual_until = Some(now + secs);
                self.note("Held", format!("by you for {}", round_minutes(secs)));
            }
            Event::Extend { secs } => {
                let left = (self.manual_left().unwrap_or(0) as i64)
                    .saturating_add(secs)
                    .min(MAX_HOLD as i64);
                if left > 0 {
                    if self.manual_left().is_none() {
                        self.note("Held", format!("by you for {}", round_minutes(left as u64)));
                    }
                    self.manual_until = Some(now + left as u64);
                } else if self.manual_until.take().is_some() {
                    self.note("Hold released", "you released it");
                    if !self.pending.is_empty() {
                        out.push(Effect::Retry { after: 0 });
                    }
                }
            }
            Event::Idle { since } => {
                if self.idle_from.is_none() {
                    self.idle_from = Some(since.min(now));
                }
            }
            Event::Holds { holds } => self.holds = holds,
            Event::Audition { on } => {
                self.auditioning = on;
                if !on && !self.pending.is_empty() {
                    out.push(Effect::Retry { after: 0 });
                }
            }
            Event::Release => {
                if self.manual_until.take().is_some() {
                    self.note("Hold released", "you released it");
                }
                if !self.pending.is_empty() {
                    out.push(Effect::Retry { after: 0 });
                }
            }
            Event::Now => {
                if self.phase == Phase::Active && !self.locked {
                    self.start_saver("you asked".into(), &mut out);
                }
            }
            Event::Stop => {
                if self.phase == Phase::Saver {
                    self.phase = Phase::Active;
                    self.saver_since = None;
                    out.push(Effect::StopSaver);
                    self.note("Saver stopped", "you asked");
                }
            }
            Event::Cheap { why } => {
                if why != self.cheap {
                    match &why {
                        Some(w) => self.note("Cheap mode", w.clone()),
                        None => self.note("Full rate", "the line is quiet again"),
                    }
                    self.cheap = why;
                }
            }
            Event::Tick => {
                if let Some(until) = self.manual_until
                    && until <= now
                {
                    self.manual_until = None;
                    self.note("Hold ran out", "its time was up");
                    if !self.pending.is_empty() {
                        out.push(Effect::Retry { after: 0 });
                    }
                }
                if let Some(due) = self.dark_due
                    && due <= now
                {
                    self.dark_due = None;
                    self.pending.insert(Station::LockedDark);
                    out.push(Effect::Retry { after: 0 });
                }
                if let Some(at) = self.lock_retry_at
                    && at <= now
                {
                    self.lock_retry_at = None;
                    if self.away() {
                        self.ask_lock("at another try".into(), &mut out);
                    }
                }
                if self.phase == Phase::Saver
                    && self.saver_since.is_some_and(|s| now.saturating_sub(s) >= STEADY)
                {
                    self.saver_fails = 0;
                    self.set_trouble("saver", None);
                }
                if let Some(at) = self.reassert_at
                    && at <= now
                {
                    self.reassert_at = None;
                    if self.phase == Phase::Dark {
                        self.reassert(&mut out);
                    }
                }
            }
        }
        dedup_retries(&mut out);
        self.mark();
        out
    }

    fn reach(&mut self, station: Station, holds: &HoldSnapshot, out: &mut Vec<Effect>) {
        match station {
            Station::Saver => {
                if self.phase != Phase::Active || self.locked {
                    return;
                }
                if let Some(why) = self.hold_reason(station, holds) {
                    return self.hold(station, why, out);
                }
                let why = if self.retrying && self.saver_fails > 0 {
                    "it had stopped on its own".into()
                } else {
                    self.why_now(self.rules.saver_span)
                };
                self.start_saver(why, out);
                self.noted_hold = None;
            }
            Station::Lock => {
                if self.locked {
                    return;
                }
                if let Some(why) = self.hold_reason(station, holds) {
                    return self.hold(station, why, out);
                }
                let why = match self.rules.lock {
                    LockAt::After(d) if !self.retrying => format!("{} idle", format_duration(d)),
                    _ => "nothing holds it now".into(),
                };
                self.ask_lock(why, out);
                self.noted_hold = None;
            }
            Station::Dark => {
                if self.phase == Phase::Dark {
                    return;
                }
                if let Some(why) = self.hold_reason(station, holds) {
                    // What holds only the screens doesn't hold the lock that
                    // comes with them: an open session is worse than a lit one.
                    if self.rules.lock == LockAt::Dark
                        && self.hold_reason(Station::Lock, holds).is_none()
                    {
                        self.ask_lock(format!("{} idle", self.rules.dark_span), out);
                    }
                    return self.hold(station, why, out);
                }
                let why = self.why_now(self.rules.dark_span);
                self.go_dark(out, why);
            }
            Station::LockedDark => {
                if !self.locked || self.phase == Phase::Dark {
                    return;
                }
                if let Some(why) = self.hold_reason(station, holds) {
                    return self.hold(station, why, out);
                }
                let why = if self.retrying {
                    "the lock screen sat still".to_string()
                } else {
                    format!("the lock screen sat still for {}", self.rules.locked_dark_span)
                };
                self.go_dark(out, why);
            }
        }
    }

    /// Why a station went ahead: its idle timeout, or a hold that ended.
    fn why_now(&self, after: Span) -> String {
        if self.retrying { "nothing holds it now".into() } else { format!("{after} idle") }
    }

    fn start_saver(&mut self, why: String, out: &mut Vec<Effect>) {
        self.phase = Phase::Saver;
        self.saver_since = Some(self.now);
        out.push(Effect::StartSaver);
        self.note("Saver started", why);
    }

    /// Ask for the lock. It counts as locked, and the saver under it stops,
    /// only once [`Event::LockConfirmed`] says it came up.
    fn ask_lock(&mut self, why: String, out: &mut Vec<Effect>) {
        if self.locked || self.locking.is_some() {
            return;
        }
        self.locking = Some(why);
        self.lock_retry_at = None;
        out.push(Effect::Lock);
    }

    /// The lock is up.
    fn lock_up(&mut self, out: &mut Vec<Effect>) {
        let asked = self.locking.take();
        if self.locked && asked.is_none() {
            return;
        }
        self.locked = true;
        self.lock_fails = 0;
        self.lock_retry_at = None;
        self.set_trouble("lock", None);
        if let Some(why) = asked {
            self.note("Locked", why);
        }
        self.pending.remove(&Station::Saver);
        if self.phase == Phase::Saver {
            // The lock screen covers the overlay; don't draw what nobody sees.
            out.push(Effect::StopSaver);
            self.phase = Phase::Active;
            self.saver_since = None;
        }
        // Only for an empty desk: someone locking by hand is typing.
        if self.phase != Phase::Dark
            && self.idle_from.is_some()
            && let Some(after) = self.rules.locked_dark
        {
            self.dark_due = Some(self.now + after);
        }
    }

    /// Whether the session was locked when someone looked.
    fn saw_lock(&mut self, locked: bool, out: &mut Vec<Effect>) {
        match (self.locking.is_some(), locked) {
            (true, true) => self.lock_up(out),
            // Asked for and not up yet: how that went comes as its own event.
            (true, false) => {}
            (false, _) => self.locked = locked,
        }
    }

    /// Turn off outputs that came back on during the dark.
    fn reassert(&mut self, out: &mut Vec<Effect>) {
        if self.reasserts >= REASSERTS {
            self.set_trouble(
                "power",
                Some("A screen keeps turning itself back on while the screens are off.".into()),
            );
            return;
        }
        self.reasserts += 1;
        out.push(Effect::ScreensOff);
        self.note("Screens off again", "a screen came back on by itself");
    }

    fn go_dark(&mut self, out: &mut Vec<Effect>, why: String) {
        if self.rules.lock == LockAt::Dark {
            self.ask_lock("with the dark".into(), out);
        }
        if self.phase == Phase::Saver {
            out.push(Effect::StopSaver);
        }
        self.phase = Phase::Dark;
        self.saver_since = None;
        self.reassert_at = None;
        self.reasserts = 0;
        self.set_trouble("power", None);
        out.push(Effect::ScreensOff);
        self.note("Screens off", why);
        self.pending.clear();
        self.held_by = None;
        self.noted_hold = None;
        self.dark_due = None;
    }

    fn hold(&mut self, station: Station, why: String, out: &mut Vec<Effect>) {
        let newly = !self.pending.contains(&station);
        self.pending.insert(station);
        if newly && self.noted_hold.as_deref() != Some(why.as_str()) {
            self.note(&format!("{} held", station.name()), why.clone());
            self.noted_hold = Some(why.clone());
        }
        self.held_by = Some(why);
        out.push(Effect::Retry { after: RETRY_SECS });
    }

    fn manual_left(&self) -> Option<u64> {
        self.manual_until.filter(|u| *u > self.now).map(|u| u - self.now)
    }

    fn hold_reason(&self, station: Station, h: &HoldSnapshot) -> Option<String> {
        if self.auditioning {
            return Some("you are auditioning hacks".into());
        }
        if let Some(left) = self.manual_left() {
            return Some(format!("held by you for {} more", round_minutes(left)));
        }
        if self.rules.inhibitors && !h.inhibitors.is_empty() {
            return Some(format!("{} is keeping the screen on", h.inhibitors.join(", ")));
        }
        if self.rules.mic && h.mic {
            return Some("a microphone is recording".into());
        }
        if self.rules.hold_on_air && h.on_air {
            return Some("Logbook is on air".into());
        }
        if self.rules.hold_meeting && h.meeting_soon && station == Station::Saver {
            return Some("a meeting is about to start (Timetable)".into());
        }
        if let Some(what) = &h.unreadable
            && matches!(station, Station::Saver | Station::Dark)
        {
            return Some(format!("{what} is not answering, so a call or a video may be on"));
        }
        // Never a lock screen: it sits still on the panel, and the music
        // plays on without it.
        let audio_holds = match self.rules.audio {
            AudioHold::All => station != Station::LockedDark,
            AudioHold::Dark => station == Station::Dark,
            AudioHold::Off => false,
        };
        if audio_holds && h.audio {
            return Some("audio is playing".into());
        }
        None
    }

    /// The lamp for waybar.
    pub fn lamp(&self) -> Lamp {
        let mut lines: Vec<String> = self.troubles.values().cloned().collect();
        let state = match self.phase {
            Phase::Saver => {
                lines.push("A hack is running. Any input dismisses it.".to_string());
                lines.push(self.rules.summary.clone());
                "saver"
            }
            Phase::Dark => {
                lines.push("The screens are off.".to_string());
                lines.push(self.rules.summary.clone());
                "dark"
            }
            Phase::Active => {
                if let Some(left) = self.manual_left() {
                    lines.push(format!(
                        "Held by you for {} more. `layover release` ends it.",
                        round_minutes(left)
                    ));
                    lines.push(self.rules.summary.clone());
                    "held"
                } else if let (Some(st), Some(why)) = (self.pending.last(), &self.held_by) {
                    lines.push(format!(
                        "{} is held: {why}. Checking again every minute.",
                        st.name()
                    ));
                    lines.push(self.rules.summary.clone());
                    "held"
                } else {
                    lines.push(self.rules.summary.clone());
                    "armed"
                }
            }
        };
        if let Some(why) = &self.cheap {
            lines.push(format!("Cheap mode: {why}, so the saver draws at half rate."));
        }
        if !self.rules.loose.is_empty() {
            lines.push(format!(
                "Looser than shipped: {}. `layover check` says what each risks.",
                self.rules.loose.join(", ")
            ));
        }
        // While the line waits, the class says how much is wrong; a saver
        // or the dark covers the bar, so its own class stands.
        let class = match state {
            "armed" | "held" => self.level().class().unwrap_or("armed"),
            running => running,
        };
        let mut lamp = Lamp::with_count(class, lines.join("\n"), self.lamp_count());
        lamp.alt = state.into();
        lamp
    }

    /// Where the line is, in a word: `armed`, `held`, `saver` or `dark`.
    pub fn state(&self) -> &'static str {
        match self.phase {
            Phase::Saver => "saver",
            Phase::Dark => "dark",
            Phase::Active
                if self.manual_left().is_some()
                    || (self.held_by.is_some() && !self.pending.is_empty()) =>
            {
                "held"
            }
            Phase::Active => "armed",
        }
    }

    /// How loudly the lamp speaks while the line waits: the loudest
    /// `[lamp]` level of everything that keeps a station from coming.
    fn level(&self) -> Level {
        let r = &self.rules;
        let l = &r.levels;
        let mine = self.auditioning || self.manual_left().is_some();
        // Your hold holds every station: it speaks as `hold`, not as them.
        let held = |st: Station| !mine && self.held_by.is_some() && self.pending.contains(&st);
        let trouble = |what: &str| self.troubles.contains_key(what);
        [
            (mine, l.hold),
            (held(Station::Saver) || r.saver_off || trouble("saver"), l.saver),
            (
                held(Station::Dark) || held(Station::LockedDark) || r.dark_off || trouble("power"),
                l.dark,
            ),
            (held(Station::Lock) || trouble("lock"), l.lock),
            (trouble("config"), l.config),
            (r.other_loose, l.loosened),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, level)| level)
        .max()
        .unwrap_or(Level::Off)
    }
}

fn round_minutes(secs: u64) -> String {
    let mins = secs.div_ceil(60).max(1);
    format_duration(Duration::from_secs(mins * 60))
}

/// Keep only the last retry request; the daemon holds one deadline.
fn dedup_retries(out: &mut Vec<Effect>) {
    let last = out.iter().rposition(|e| matches!(e, Effect::Retry { .. }));
    if let Some(last) = last {
        let mut i = 0;
        out.retain(|e| {
            let keep = !matches!(e, Effect::Retry { .. }) || i == last;
            i += 1;
            keep
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;

    fn model(toml: &str) -> Model {
        Model::new(&Config::parse(toml).unwrap())
    }

    fn quiet() -> HoldSnapshot {
        HoldSnapshot::default()
    }

    fn video() -> HoldSnapshot {
        HoldSnapshot { inhibitors: vec!["mpv".into()], ..Default::default() }
    }

    fn music() -> HoldSnapshot {
        HoldSnapshot { audio: true, ..Default::default() }
    }

    fn reach(m: &mut Model, now: u64, station: Station, holds: HoldSnapshot) -> Vec<Effect> {
        let locked = m.locked();
        m.step(now, Event::Reached { station, holds, locked })
    }

    #[test]
    fn saver_then_dark_locks_with_the_dark_and_wakes_on_input() {
        let mut m = model("");
        assert_eq!(reach(&mut m, 900, Station::Saver, quiet()), [StartSaver]);
        assert_eq!(m.lamp().class, "saver");
        assert_eq!(reach(&mut m, 3600, Station::Dark, quiet()), [Lock, StopSaver, ScreensOff]);
        assert_eq!(m.lamp().class, "dark");
        assert_eq!(m.step(3700, Event::Resumed), [ScreensOn]);
        assert_eq!(m.phase(), Phase::Active);
    }

    #[test]
    fn input_during_the_saver_stops_it() {
        let mut m = model("");
        reach(&mut m, 900, Station::Saver, quiet());
        assert_eq!(m.step(950, Event::Resumed), [StopSaver]);
    }

    #[test]
    fn a_video_holds_the_saver_until_it_stops() {
        let mut m = model("");
        assert_eq!(reach(&mut m, 900, Station::Saver, video()), [Retry { after: 60 }]);
        let lamp = m.lamp();
        assert_eq!(lamp.class, "warn", "the saver held is amber");
        assert!(lamp.tooltip.contains("mpv is keeping the screen on"), "{}", lamp.tooltip);
        assert_eq!(
            m.step(960, Event::Retry { holds: video(), locked: false }),
            [Retry { after: 60 }]
        );
        assert_eq!(m.step(1020, Event::Retry { holds: quiet(), locked: false }), [StartSaver]);
    }

    #[test]
    fn audio_holds_the_dark_but_not_the_saver() {
        let mut m = model("");
        assert_eq!(reach(&mut m, 900, Station::Saver, music()), [StartSaver]);
        let mut off = model("[line]\nlock = \"off\"");
        reach(&mut off, 900, Station::Saver, music());
        assert_eq!(reach(&mut off, 3600, Station::Dark, music()), [Retry { after: 60 }]);
        assert_eq!(off.phase(), Phase::Saver, "the saver keeps running while held");
        assert_eq!(
            off.step(3660, Event::Retry { holds: quiet(), locked: false }),
            [StopSaver, ScreensOff]
        );
    }

    #[test]
    fn audio_never_holds_the_lock_or_keeps_a_lock_screen_lit() {
        let mut m = model("");
        reach(&mut m, 900, Station::Saver, music());
        assert_eq!(reach(&mut m, 3600, Station::Dark, music()), [Lock, Retry { after: 60 }]);
        assert_eq!(m.phase(), Phase::Saver);
        assert_eq!(m.step(3602, Event::LockConfirmed), [StopSaver]);
        assert_eq!(m.step(3662, Event::Tick), [Retry { after: 0 }]);
        assert_eq!(m.step(3662, Event::Retry { holds: music(), locked: true }), [ScreensOff]);

        let mut hand = model("[holds]\naudio = \"all\"");
        assert_eq!(
            hand.step(
                60,
                Event::Reached { station: Station::LockedDark, holds: music(), locked: true }
            ),
            [ScreensOff]
        );
    }

    #[test]
    fn a_lock_that_fails_is_tried_again_and_never_counts_as_locked() {
        let mut m = model("[line]\nlock = \"20m\"");
        reach(&mut m, 900, Station::Saver, quiet());
        assert_eq!(reach(&mut m, 1200, Station::Lock, quiet()), [Lock]);
        let failed = || Event::LockFailed { why: "hyprlock exited with 1".into() };
        assert!(m.step(1201, failed()).is_empty());
        assert!(!m.locked());
        assert_eq!(m.phase(), Phase::Saver, "the saver stays up");
        assert!(m.lamp().tooltip.starts_with("The lock failed"), "{}", m.lamp().tooltip);
        assert!(m.step(1205, Event::Tick).is_empty());
        assert_eq!(m.step(1206, Event::Tick), [Lock]);
        m.step(1207, failed());
        assert_eq!(whats(&m).iter().filter(|w| w.starts_with("Lock failed")).count(), 1);
        // Back at the desk: no lock in their face, but the lamp still says so.
        m.step(1210, Event::Resumed);
        assert!(m.step(1300, Event::Tick).is_empty());
        assert_eq!(m.lamp().class, "error");
        m.step(1310, Event::LockAsked);
        m.step(1311, Event::LockConfirmed);
        assert_eq!(m.lamp().class, "armed");
        assert!(!whats(&m).iter().any(|w| w.starts_with("Locked: 20m")));
    }

    #[test]
    fn a_lock_that_fails_with_the_dark_is_tried_again_in_the_dark() {
        let mut m = model("");
        assert_eq!(reach(&mut m, 3600, Station::Dark, quiet()), [Lock, ScreensOff]);
        m.step(3601, Event::LockFailed { why: "no config".into() });
        assert_eq!(m.step(3606, Event::Tick), [Lock]);
        assert!(m.step(3608, Event::LockConfirmed).is_empty(), "already dark");
        assert!(m.locked());
    }

    #[test]
    fn a_crashed_lock_is_started_again() {
        let mut m = model("");
        reach(&mut m, 3600, Station::Dark, quiet());
        m.step(3602, Event::LockConfirmed);
        m.step(4000, Event::LockFailed { why: "it crashed".into() });
        assert_eq!(m.step(4005, Event::Tick), [Lock]);
    }

    #[test]
    fn a_saver_that_dies_on_an_empty_desk_is_started_again() {
        let mut m = model("");
        reach(&mut m, 900, Station::Saver, quiet());
        assert_eq!(m.step(901, Event::SaverExited), [Retry { after: 5 }]);
        let retry = || Event::Retry { holds: quiet(), locked: false };
        assert_eq!(m.step(906, retry()), [StartSaver]);
        assert_eq!(m.step(907, Event::SaverExited), [Retry { after: 15 }]);
        assert_eq!(m.step(922, retry()), [StartSaver]);
        assert_eq!(m.step(923, Event::SaverExited), [Retry { after: 30 }]);
        assert!(m.lamp().tooltip.starts_with("The saver keeps failing"));
        assert_eq!(m.step(953, retry()), [StartSaver]);
        m.step(1020, Event::Tick);
        assert_eq!(m.lamp().class, "saver");
        assert!(!m.lamp().tooltip.contains("failing"), "a steady run clears it");
        // Input that dismissed it: the exit can come first.
        m.step(1030, Event::SaverExited);
        assert!(m.step(1030, Event::Resumed).is_empty());
        assert!(!m.waiting());
    }

    #[test]
    fn an_output_that_comes_back_lit_is_turned_off_again() {
        let mut m = model("");
        reach(&mut m, 3600, Station::Dark, quiet());
        m.step(3615, Event::OutputAdded);
        assert!(m.step(3616, Event::Tick).is_empty(), "it gets a moment to settle");
        assert_eq!(m.step(3620, Event::Tick), [ScreensOff]);
        for i in 0..10 {
            m.step(3700 + i * 10, Event::OutputAdded);
            m.step(3705 + i * 10, Event::Tick);
        }
        assert!(m.lamp().tooltip.contains("keeps turning itself back on"));
        m.step(4000, Event::OutputAdded);
        assert_eq!(m.step(4001, Event::Resumed), [ScreensOn]);
        assert!(m.step(4010, Event::Tick).is_empty(), "never against someone at the desk");
        m.step(4011, Event::OutputAdded);
        assert!(m.step(4020, Event::Tick).is_empty());
    }

    #[test]
    fn a_daemon_that_starts_in_the_dark_wakes_the_screens() {
        let mut m = model("");
        m.step(0, Event::FoundDark);
        assert_eq!(m.step(5, Event::Resumed), [ScreensOn]);
    }

    #[test]
    fn now_works_again_after_an_unlock() {
        let mut m = model("");
        reach(&mut m, 3600, Station::Dark, quiet());
        m.step(3601, Event::LockConfirmed);
        m.step(3700, Event::Resumed);
        assert!(m.step(3701, Event::Now).is_empty(), "still locked");
        m.step(3710, Event::LockSeen { locked: false });
        assert_eq!(m.step(3711, Event::Now), [StartSaver]);
    }

    #[test]
    fn sleep_and_logind_lock_the_session_once() {
        let mut m = model("");
        assert_eq!(m.step(10, Event::Sleep), [Lock]);
        assert!(m.step(10, Event::LockAsked).is_empty(), "one lock at a time");
        m.step(11, Event::LockConfirmed);
        assert!(m.step(11, Event::Sleep).is_empty());
        assert!(m.step(80, Event::Tick).is_empty(), "someone is at the desk");
        let mut off = model("[line]\nlock = \"off\"");
        assert!(off.step(10, Event::Sleep).is_empty());
        let mut key = model("[line]\nlock_before_sleep = false");
        assert!(key.step(10, Event::Sleep).is_empty());
    }

    #[test]
    fn an_unreadable_source_holds_the_saver_but_not_the_lock() {
        let mut m = model("[line]\nlock = \"20m\"");
        let mute = HoldSnapshot { unreadable: Some("pactl".into()), ..Default::default() };
        assert_eq!(reach(&mut m, 900, Station::Saver, mute.clone()), [Retry { after: 60 }]);
        assert_eq!(reach(&mut m, 1200, Station::Lock, mute), [Lock]);
    }

    #[test]
    fn a_hold_of_any_length_fits() {
        let mut m = model("");
        m.step(5, Event::Hold { secs: u64::MAX });
        assert_eq!(m.lamp().class, "error");
        m.step(6, Event::Extend { secs: i64::MAX });
        m.step(6, Event::Extend { secs: i64::MIN });
        assert_eq!(m.lamp().class, "armed");
    }

    #[test]
    fn audio_all_holds_the_saver_too() {
        let mut m = model("[holds]\naudio = \"all\"");
        assert_eq!(reach(&mut m, 900, Station::Saver, music()), [Retry { after: 60 }]);
    }

    #[test]
    fn when_saver_and_dark_were_both_held_the_dark_wins() {
        let mut m = model("");
        reach(&mut m, 900, Station::Saver, video());
        reach(&mut m, 3600, Station::Dark, video());
        assert_eq!(
            m.step(3660, Event::Retry { holds: quiet(), locked: false }),
            [Lock, ScreensOff]
        );
    }

    #[test]
    fn a_hand_lock_goes_dark_after_a_minute() {
        let mut m = model("");
        assert_eq!(
            m.step(
                60,
                Event::Reached { station: Station::LockedDark, holds: quiet(), locked: true }
            ),
            [ScreensOff]
        );
    }

    #[test]
    fn the_short_timeout_does_nothing_without_a_lock() {
        let mut m = model("");
        assert!(reach(&mut m, 60, Station::LockedDark, quiet()).is_empty());
    }

    #[test]
    fn a_timed_lock_stops_the_saver_and_goes_dark_a_minute_later() {
        let mut m = model("[line]\nlock = \"20m\"");
        reach(&mut m, 900, Station::Saver, quiet());
        assert_eq!(reach(&mut m, 1200, Station::Lock, quiet()), [Lock]);
        assert_eq!(m.phase(), Phase::Saver, "the saver covers the desk until the lock does");
        assert_eq!(m.step(1200, Event::LockConfirmed), [StopSaver]);
        assert!(m.step(1230, Event::Tick).is_empty());
        assert_eq!(m.step(1260, Event::Tick), [Retry { after: 0 }]);
        assert_eq!(m.step(1260, Event::Retry { holds: quiet(), locked: true }), [ScreensOff]);
    }

    #[test]
    fn no_saver_over_a_lock_screen() {
        let mut m = model("");
        assert!(
            m.step(900, Event::Reached { station: Station::Saver, holds: quiet(), locked: true })
                .is_empty()
        );
    }

    #[test]
    fn a_manual_hold_holds_everything_until_it_runs_out() {
        let mut m = model("");
        m.step(0, Event::Hold { secs: 3600 });
        assert_eq!(m.lamp().class, "error");
        assert!(m.lamp().tooltip.contains("1h more"), "{}", m.lamp().tooltip);
        assert_eq!(reach(&mut m, 900, Station::Saver, quiet()), [Retry { after: 60 }]);
        assert_eq!(m.step(3600, Event::Tick), [Retry { after: 0 }]);
        assert_eq!(m.step(3600, Event::Retry { holds: quiet(), locked: false }), [StartSaver]);
    }

    #[test]
    fn the_lamp_counts_down_the_last_five_minutes_before_the_saver() {
        let mut m = model("");
        m.step(10, Event::Idle { since: 0 });
        assert_eq!(m.lamp().text, crate::lamp::MOON, "no count with 15m to go");
        m.step(600, Event::Tick);
        assert_eq!(m.lamp().text, format!("{} 5m", crate::lamp::MOON));
        m.step(841, Event::Tick);
        assert_eq!(m.lamp().text, format!("{} 1m", crate::lamp::MOON));
        assert_eq!(m.idle_secs(), 841);
        m.step(842, Event::Resumed);
        assert_eq!(m.lamp().text, crate::lamp::MOON);
        assert_eq!(m.idle_secs(), 0);
    }

    #[test]
    fn input_after_a_short_idle_stops_the_count_and_changes_nothing_else() {
        let mut m = model("");
        m.step(0, Event::Hold { secs: 3600 });
        m.step(10, Event::Idle { since: 0 });
        assert!(m.step(300, Event::Resumed).is_empty());
        assert_eq!(m.idle_secs(), 0);
        assert_eq!(m.lamp().class, "error", "input doesn't end your hold");
    }

    #[test]
    fn a_reached_station_tells_how_long_the_desk_was_idle() {
        let mut m = model("");
        m.step(1000, Event::Hold { secs: 3600 });
        reach(&mut m, 1900, Station::Saver, quiet());
        assert_eq!(m.idle_secs(), 900);
    }

    #[test]
    fn scrolling_lengthens_shortens_and_releases_a_hold() {
        let mut m = model("");
        m.step(0, Event::Extend { secs: 900 });
        assert_eq!(m.lamp().class, "error");
        assert_eq!(m.lamp().text, format!("{} 15m", crate::lamp::MOON));
        m.step(60, Event::Extend { secs: 900 });
        assert_eq!(m.lamp().text, format!("{} 29m", crate::lamp::MOON));
        assert_eq!(whats(&m), ["Held: by you for 15m"], "a longer hold is not a new one");
        m.step(120, Event::Extend { secs: -1800 });
        assert_eq!(m.lamp().class, "armed");
        assert_eq!(whats(&m), ["Held: by you for 15m", "Hold released: you released it"]);
    }

    #[test]
    fn the_drawer_says_what_each_hold_stops() {
        let mut m = model("");
        m.step(0, Event::Holds { holds: music() });
        let h = m.holding();
        assert_eq!(h.len(), 1);
        assert!(h[0].effect.contains("dark only"), "{}", h[0].effect);
        m.step(0, Event::Hold { secs: 600 });
        assert!(m.holding()[0].mine);
        let s = m.snapshot(&|_| String::new(), None, vec![], vec!["starfield".into()], 0);
        assert_eq!(s.hold_mins, Some(10));
        assert_eq!(s.rail.saver, Some(15));
        assert_eq!(s.rail.lock, Some(60), "the lock comes with the dark");
        assert_eq!(s.up_next, ["starfield"]);
    }

    #[test]
    fn audition_holds_the_line_until_it_ends() {
        let mut m = model("");
        m.step(0, Event::Audition { on: true });
        assert_eq!(reach(&mut m, 900, Station::Saver, quiet()), [Retry { after: 60 }]);
        assert!(m.lamp().tooltip.contains("auditioning"), "{}", m.lamp().tooltip);
        assert_eq!(m.step(950, Event::Audition { on: false }), [Retry { after: 0 }]);
        assert_eq!(m.step(950, Event::Retry { holds: quiet(), locked: false }), [StartSaver]);
    }

    #[test]
    fn the_day_strip_spans_each_state_and_the_run_says_what_it_showed() {
        let mut m = model("");
        reach(&mut m, 900, Station::Saver, quiet());
        m.step(1500, Event::Resumed);
        m.attach_run(vec!["starfield".into(), "night-mail".into()], 600);
        let day = m.day(-3600);
        let states: Vec<_> = day.spans.iter().map(|s| s.state.as_str()).collect();
        assert_eq!(states, ["armed", "saver"]);
        assert_eq!(day.saver_mins, 10);
        assert!((day.spans[1].from - 4500.0 / 86_400.0).abs() < 1e-4);
        let s = m.snapshot(&|_| String::new(), None, vec![], vec![], -3600);
        let started = s.history.iter().find(|h| h.what == "Saver started").unwrap();
        assert_eq!(started.hacks, ["starfield", "night-mail"]);
        assert!(started.why.ends_with("ran 10m"), "{}", started.why);
    }

    #[test]
    fn release_retries_right_away() {
        let mut m = model("");
        m.step(0, Event::Hold { secs: 3600 });
        reach(&mut m, 900, Station::Saver, quiet());
        assert_eq!(m.step(950, Event::Release), [Retry { after: 0 }]);
    }

    #[test]
    fn now_starts_the_saver_and_its_exit_ends_it() {
        let mut m = model("");
        assert_eq!(m.step(5, Event::Now), [StartSaver]);
        assert!(m.step(9, Event::SaverExited).is_empty());
        assert_eq!(m.phase(), Phase::Active);
    }

    #[test]
    fn lock_off_never_locks() {
        let mut m = model("[line]\nlock = \"off\"");
        assert_eq!(reach(&mut m, 3600, Station::Dark, quiet()), [ScreensOff]);
    }

    #[test]
    fn inhibitors_can_be_turned_off() {
        let mut m = model("[holds]\ninhibitors = false");
        assert_eq!(reach(&mut m, 900, Station::Saver, video()), [StartSaver]);
    }

    fn whats(m: &Model) -> Vec<String> {
        m.history().map(|e| format!("{}: {}", e.what, e.why)).collect()
    }

    #[test]
    fn history_tells_the_story_once() {
        let mut m = model("");
        reach(&mut m, 900, Station::Saver, video());
        m.step(960, Event::Retry { holds: video(), locked: false });
        m.step(1020, Event::Retry { holds: video(), locked: false });
        m.step(1080, Event::Retry { holds: quiet(), locked: false });
        reach(&mut m, 3600, Station::Dark, quiet());
        m.step(3602, Event::LockConfirmed);
        m.step(3700, Event::Resumed);
        assert_eq!(
            whats(&m),
            [
                "The saver held: mpv is keeping the screen on",
                "Saver started: nothing holds it now",
                "Screens off: 1h idle",
                "Locked: with the dark",
                "Screens on: input came back",
            ]
        );
    }

    #[test]
    fn history_keeps_the_last_fifty() {
        let mut m = model("");
        for i in 0..60 {
            m.step(i, Event::Hold { secs: 60 });
        }
        assert_eq!(m.history().count(), HISTORY);
    }

    #[test]
    fn the_snapshot_is_newest_first_and_names_the_hack_only_while_it_runs() {
        let mut m = model("");
        let clock = |t: u64| format!("t{t}");
        assert_eq!(m.snapshot(&clock, Some("Starfield".into()), vec![], vec![], 0).hack, None);
        m.step(5, Event::Now);
        m.step(9, Event::Hold { secs: 3600 });
        let s = m.snapshot(&clock, Some("Starfield".into()), vec![], vec![], 0);
        assert_eq!(s.hack.as_deref(), Some("Starfield"));
        assert_eq!(s.headline, "Saver running");
        assert_eq!(s.history[0].what, "Held");
        assert_eq!(s.history[0].time, "t9");
        assert!(s.manual_hold);
        assert_eq!(s.stations.len(), 4);
    }

    #[test]
    fn logbook_on_air_holds_everything() {
        let air = HoldSnapshot { on_air: true, ..Default::default() };
        let mut m = model("");
        assert_eq!(reach(&mut m, 900, Station::Saver, air.clone()), [Retry { after: 60 }]);
        assert!(m.lamp().tooltip.contains("Logbook is on air"), "{}", m.lamp().tooltip);
        assert_eq!(reach(&mut m, 3600, Station::Dark, air), [Retry { after: 60 }]);
        let mut off = model("[feeds]\nhold_on_air = false");
        let air = HoldSnapshot { on_air: true, ..Default::default() };
        assert_eq!(reach(&mut off, 900, Station::Saver, air), [StartSaver]);
    }

    #[test]
    fn a_meeting_soon_holds_only_the_saver() {
        let soon = HoldSnapshot { meeting_soon: true, ..Default::default() };
        let mut m = model("");
        assert_eq!(reach(&mut m, 900, Station::Saver, soon.clone()), [Retry { after: 60 }]);
        assert!(m.lamp().tooltip.contains("meeting"), "{}", m.lamp().tooltip);
        assert_eq!(reach(&mut m, 3600, Station::Dark, soon), [Lock, ScreensOff]);
    }

    #[test]
    fn cheap_mode_is_noted_once_and_shown() {
        let mut m = model("");
        let why = Some("a heavy build runs".to_string());
        assert!(m.step(5, Event::Cheap { why: why.clone() }).is_empty());
        m.step(6, Event::Cheap { why: why.clone() });
        assert_eq!(m.cheap(), Some("a heavy build runs"));
        assert!(
            m.lamp().tooltip.contains("Cheap mode: a heavy build runs"),
            "{}",
            m.lamp().tooltip
        );
        m.step(9, Event::Cheap { why: None });
        let told: Vec<_> = m.history().map(|e| e.what.as_str()).collect();
        assert_eq!(told, ["Cheap mode", "Full rate"]);
        assert_eq!(m.snapshot(&|_| String::new(), None, vec![], vec![], 0).cheap, None);
    }

    #[test]
    fn a_loosened_config_shows_on_the_lamp() {
        let m = model("[line]\ndark = \"off\"");
        let lamp = m.lamp();
        assert_eq!(lamp.class, "error", "screens that never rest are red");
        assert!(lamp.tooltip.contains("line.dark = off"), "{}", lamp.tooltip);
        assert_eq!(model("[line]\nsaver = \"off\"").lamp().class, "warn");
        assert_eq!(model("").lamp().class, "armed");
    }

    #[test]
    fn values_that_only_cost_render_power_keep_the_moon_dim() {
        let m = model("[power]\nmode = \"off\"\n[feeds]\ncheap = false");
        let lamp = m.lamp();
        assert_eq!(lamp.class, "armed");
        assert!(
            lamp.tooltip.contains("power.mode = off"),
            "the tooltip still says: {}",
            lamp.tooltip
        );
        let loud = model("[power]\nmode = \"off\"\n[lamp]\nloosened = \"warn\"");
        assert_eq!(loud.lamp().class, "warn");
    }

    #[test]
    fn the_lamp_takes_the_loudest_level_of_what_is_wrong() {
        // A meeting holds only the saver: amber.
        let mut m = model("");
        let meeting = HoldSnapshot { meeting_soon: true, ..quiet() };
        reach(&mut m, 900, Station::Saver, meeting);
        assert_eq!((m.state(), m.lamp().class.as_str()), ("held", "warn"));
        assert_eq!(m.lamp().alt, "held");
        // A video at the dark holds the panel lit: red.
        let mut m = model("[line]\nlock = \"off\"");
        reach(&mut m, 900, Station::Saver, video());
        reach(&mut m, 3600, Station::Dark, video());
        assert_eq!(m.lamp().class, "error");
        // Your own hold speaks as `hold`, not as the stations it holds.
        let mut m = model("[lamp]\nhold = \"warn\"");
        m.step(0, Event::Hold { secs: 3600 });
        reach(&mut m, 1800, Station::Dark, quiet());
        assert_eq!(m.lamp().class, "warn");
        let mut m = model("[lamp]\nhold = \"off\"");
        m.step(0, Event::Hold { secs: 3600 });
        assert_eq!(m.lamp().class, "armed");
        assert_eq!(m.state(), "held");
    }

    #[test]
    fn a_running_saver_keeps_its_own_class() {
        let mut m = model("[line]\ndark = \"off\"");
        reach(&mut m, 900, Station::Saver, quiet());
        assert_eq!(m.lamp().class, "saver");
    }
}
