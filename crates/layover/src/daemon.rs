//! `layover daemon`: the I/O around `layover_core::state::Model`. It turns
//! idle notifications, socket requests and child exits into events, gathers
//! holds when a station is reached, and carries out the effects. Rules about
//! what happens when belong in the model, with a test.

use crate::log::log;
use crate::looker::{self, Look};
use crate::wayland::{self, Screens};
use anyhow::{Context, Result, bail};
use layover_core::board::{BoardEvent, HackView};
use layover_core::config::{Config, Weight};
use layover_core::config_edit;
use layover_core::feeds::{self, Desk, Feed, LampLine, LineUpdate, Reading};
use layover_core::holds::HoldSnapshot;
use layover_core::lamp::Lamp;
use layover_core::paths;
use layover_core::protocol::{Reply, Request};
use layover_core::state::{Effect, Event, Model, Phase, Station};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub enum Msg {
    Idled(Station),
    /// The idle probe fired: no input for `wayland::PROBE_SECS`.
    IdleProbe,
    Resumed,
    WaylandGone(String),
    Request(Request, Sender<Reply>),
    /// A lamp subscriber, with an id for when it goes.
    Watch(u64, Sender<String>),
    /// A drawer subscribed, with an id for when it goes.
    Board(u64, Sender<String>),
    /// A drawer's socket closed.
    BoardGone(u64),
    /// A drawer opened (true) or closed (false).
    BoardVisible(u64, bool),
    SaverExited {
        pid: u32,
        status: String,
    },
    /// A tool's lamp line, or None when its feed ended.
    Feed(Feed, Option<LampLine>),
    /// The saver subscribed to the line.
    LineWatch(u64, Sender<String>),
    /// A lamp or line subscriber's socket closed.
    SubscriberGone(u64),
    /// Audition started (true) or its connection closed (false).
    Audition(bool),
    /// Whether the picture folder has pictures, from the thread that looks.
    Pictures(bool),
    /// What the looker read, for what and when it was asked.
    Looked {
        generation: u64,
        look: Look,
        holds: Option<HoldSnapshot>,
        locked: bool,
    },
    /// The lock came up, failed (and why), or ended because someone unlocked.
    LockUp,
    LockFailed(String),
    Unlocked,
    /// logind asked for the lock (`loginctl lock-session`).
    LockAsked,
    /// The machine is going to sleep, and waits for an answer.
    Sleep(Sender<()>),
    /// An output appeared.
    OutputAdded,
    /// The compositor refused to change an output's power.
    PowerFailed,
}

const TICK: Duration = Duration::from_secs(5);
/// How often the holds are read while a drawer is connected.
const HOLDS_EVERY: Duration = Duration::from_secs(30);

/// How often the picture folder is looked at while it has pictures, and
/// while it has none (a share that is down, an empty folder).
const PICTURES_EVERY: Duration = Duration::from_secs(300);
const PICTURES_RETRY: Duration = Duration::from_secs(30);

/// How long a saver told to stop gets before it is killed.
const STOP_WAIT: Duration = Duration::from_secs(3);

/// A subscriber that doesn't read for this long is dropped.
const WRITE_WAIT: Duration = Duration::from_secs(5);

/// The exit status when another daemon holds the socket (EX_TEMPFAIL).
pub const ALREADY_RUNNING: i32 = 75;

struct Daemon {
    cfg: Config,
    model: Model,
    screens: Screens,
    /// Seconds since boot when the daemon started, suspend included.
    started: u64,
    exe: SelfExe,
    /// Asks the looker what holds the line.
    ask: Sender<(u64, Look)>,
    /// Goes up whenever input comes back: answers from before are stale.
    generation: u64,
    /// A board look is on its way.
    board_look: bool,
    /// The lock program this daemon started, while it runs (0: none).
    lock_pid: Arc<AtomicU32>,
    /// The sleep waiting for the lock.
    sleeping: Option<Sender<()>>,
    saver_pid: Option<u32>,
    /// When a saver told to stop is killed.
    stop_by: Option<Instant>,
    /// A saver was asked for while the last one was still stopping.
    start_wanted: bool,
    retry_at: Option<u64>,
    watchers: Vec<(u64, Sender<String>)>,
    last_lamp: Option<Lamp>,
    tx: Sender<Msg>,
    warned_no_power: bool,
    /// Drawers subscribed to snapshots (one, normally).
    boards: Vec<(u64, Sender<String>)>,
    last_snapshot: String,
    /// A show waiting for a drawer that is starting.
    pending_board: Option<String>,
    board_started: Option<Instant>,
    saver_started: Option<Instant>,
    /// Unix seconds when the daemon started, for the history's clock.
    started_wall: u64,
    rotation: Vec<&'static layover_hacks::Hack>,
    /// Whether the picture folder had pictures when it was last looked at.
    pictures: bool,
    /// The `[saver]` the thread that looks works from.
    pictures_cfg: std::sync::Arc<std::sync::Mutex<layover_core::config::Saver>>,
    /// Each hack's wear key under this config: a wear test of another shader,
    /// renderer or care is stale.
    wear_keys: BTreeMap<&'static str, String>,
    /// Where in the rotation the next run starts.
    next_at: usize,
    /// A hack you asked to start the next run.
    pinned: Option<&'static layover_hacks::Hack>,
    /// The order the running saver was given.
    run: Vec<&'static layover_hacks::Hack>,
    /// When the holds were last read for an open drawer.
    holds_read: Option<Instant>,
    /// Drawers that are open on screen: the holds are read only for them.
    boards_open: std::collections::HashSet<u64>,
    /// What each tool's lamp says, and all of it put together.
    readings: BTreeMap<Feed, Reading>,
    desk: Desk,
    /// Savers subscribed to the line, and the last update they got.
    line_watchers: Vec<(u64, Sender<String>)>,
    last_line: String,
}

/// Seconds since boot, suspend included, so a time kept through a sleep
/// still tells the hour it happened.
fn boot_secs() -> u64 {
    // SAFETY: clock_gettime writes only into our own struct.
    unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts);
        ts.tv_sec as u64
    }
}

/// This program, as it was when it started. An upgrade replaces the file
/// under a running daemon; what it starts must still be there, and be the
/// same build.
struct SelfExe {
    path: PathBuf,
    id: Option<(u64, u64)>,
}

impl SelfExe {
    fn new() -> Result<SelfExe> {
        let path = std::env::current_exe().context("finding my own binary")?;
        let id = std::fs::metadata(&path).ok().map(|m| (m.dev(), m.ino()));
        Ok(SelfExe { path, id })
    }

    /// The binary to run: the file, or the running image when the file has
    /// been replaced.
    fn program(&self) -> PathBuf {
        let now = std::fs::metadata(&self.path).ok().map(|m| (m.dev(), m.ino()));
        if now.is_some() && now == self.id { self.path.clone() } else { "/proc/self/exe".into() }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(self.program());
        c.arg0("layover");
        c
    }

    /// `layover-board` next to this binary, else by name.
    fn board(&self) -> PathBuf {
        self.path
            .parent()
            .map(|d| d.join("layover-board"))
            .filter(|p| p.exists())
            .unwrap_or_else(|| "layover-board".into())
    }
}

/// Runs the daemon. `problems` is what was wrong with the config, when only
/// part of it could be used.
pub fn run(cfg: Config, problems: Vec<String>) -> Result<()> {
    let socket = paths::socket();
    if let Some(dir) = socket.parent() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
    }
    if UnixStream::connect(&socket).is_ok() {
        // 75: one daemon is running, so this is not a failure to restart.
        eprintln!("layover: a daemon is already running ({})", socket.display());
        std::process::exit(ALREADY_RUNNING);
    }
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)
        .with_context(|| format!("listening on {}", socket.display()))?;

    let (tx, rx) = mpsc::channel();
    let (screens, offer) = wayland::start(&cfg, tx.clone())?;

    log(&format!("started: {} · {}", crate::VERSION, cfg.summary()));
    for p in &problems {
        log(&format!("config: {p}; that setting is not used"));
    }
    match offer.idle {
        wayland::Idle::Input => {}
        wayland::Idle::OldProtocol => log(
            "the compositor has ext-idle-notify version 1 only: every idle inhibitor holds the line, holds.ignore can't apply",
        ),
        wayland::Idle::NoHyprland => log(
            "no Hyprland socket to read idle inhibitors from: every idle inhibitor holds the line, holds.ignore can't apply",
        ),
    }
    if !offer.output_power {
        if cfg.line.dark_command.is_empty() {
            log(
                "the compositor has no wlr-output-power-management and line.dark_command is empty: Layover can't turn the screens off",
            );
        } else {
            log("no wlr-output-power-management: using line.dark_command and line.wake_command");
        }
    }
    for l in cfg.loosened() {
        log(&format!("looser than shipped: {l}"));
    }
    for n in cfg.notes() {
        log(&format!("note: {n}"));
    }

    spawn_listener(listener, tx.clone());
    crate::feeds::start(&cfg.feeds, &tx);
    crate::logind::start(&cfg, tx.clone());
    let lock_pid = Arc::new(AtomicU32::new(0));
    let ask = looker::start(&cfg, lock_pid.clone(), tx.clone());
    for u in layover_hacks::unknown_ids(&cfg.saver) {
        log(&format!("note: {u}"));
    }
    let rotation =
        layover_hacks::run_order_with(&cfg.saver, false).map_err(|e| anyhow::anyhow!(e))?;
    let pictures_cfg = std::sync::Arc::new(std::sync::Mutex::new(cfg.saver.clone()));
    watch_pictures(pictures_cfg.clone(), tx.clone());
    let started_wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let wear_keys = layover_hacks::HACKS
        .iter()
        .map(|h| (h.id, layover_hacks::wear::key(h, &cfg.care)))
        .collect();
    let mut d = Daemon {
        wear_keys,
        model: Model::new(&cfg),
        cfg,
        screens,
        started: boot_secs(),
        exe: SelfExe::new()?,
        ask,
        generation: 0,
        board_look: false,
        lock_pid,
        sleeping: None,
        saver_pid: None,
        stop_by: None,
        start_wanted: false,
        retry_at: None,
        watchers: Vec::new(),
        last_lamp: None,
        tx,
        warned_no_power: false,
        boards: Vec::new(),
        last_snapshot: String::new(),
        pending_board: None,
        board_started: None,
        saver_started: None,
        started_wall,
        rotation,
        pictures: false,
        pictures_cfg,
        next_at: 0,
        pinned: None,
        run: Vec::new(),
        holds_read: None,
        boards_open: Default::default(),
        readings: BTreeMap::new(),
        desk: Desk::default(),
        line_watchers: Vec::new(),
        last_line: String::new(),
    };
    if let Some(first) = problems.first() {
        let more = match problems.len() {
            1 => String::new(),
            n => format!(" (and {} more)", n - 1),
        };
        d.model.set_trouble(
            "config",
            Some(format!(
                "Part of layover.toml is not used: {first}{more}. `layover check` lists it."
            )),
        );
    }
    if offer.all_off {
        log("the screens were off when Layover started");
        d.step(Event::FoundDark);
    }
    d.look(Look::Lock);
    d.serve(rx)
}

impl Daemon {
    fn now(&self) -> u64 {
        boot_secs().saturating_sub(self.started)
    }

    /// Ask the looker; the answer comes back as [`Msg::Looked`].
    fn look(&mut self, look: Look) {
        if matches!(look, Look::Board) {
            if self.board_look {
                return;
            }
            self.board_look = true;
        }
        let _ = self.ask.send((self.generation, look));
    }

    fn looked(&mut self, fresh: bool, look: Look, holds: Option<HoldSnapshot>, locked: bool) {
        let holds = holds.map(|mut h| {
            h.on_air = self.desk.on_air;
            h.meeting_soon = self.desk.meeting_soon;
            h
        });
        match (look, holds) {
            (Look::Station(station), Some(holds)) if fresh => {
                log(&format!("idle: {station:?} reached{}", describe_holds(&holds, locked)));
                self.step(Event::Reached { station, holds, locked });
            }
            (Look::Retry, Some(holds)) if fresh => self.step(Event::Retry { holds, locked }),
            (Look::Board, Some(holds)) => {
                self.board_look = false;
                self.holds_read = Some(Instant::now());
                self.step(Event::Holds { holds });
                self.step(Event::LockSeen { locked });
            }
            (Look::Lock, _) => self.step(Event::LockSeen { locked }),
            (Look::Now(reply), _) => {
                self.step(Event::LockSeen { locked });
                self.step(Event::Now);
                let refused = match self.model.phase() {
                    Phase::Saver => None,
                    Phase::Dark => Some("the screens are off"),
                    Phase::Active if self.model.locked() => Some("the session is locked"),
                    Phase::Active => Some("the saver could not start (see the daemon log)"),
                };
                let _ = reply.send(match refused {
                    None => Reply::Lamp(self.model.lamp()),
                    Some(why) => Reply::Error { error: why.into() },
                });
            }
            // Input came back since: what it was asked for is off.
            _ => {}
        }
    }

    fn serve(&mut self, rx: Receiver<Msg>) -> Result<()> {
        let mut next_tick = Instant::now() + TICK;
        loop {
            let wait = next_tick.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                Ok(msg) => self.handle(msg)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("every sender is gone"),
            }
            if Instant::now() >= next_tick {
                next_tick = Instant::now() + TICK;
                self.step(Event::Tick);
                if !self.boards_open.is_empty()
                    && self.holds_read.is_none_or(|t| t.elapsed() >= HOLDS_EVERY)
                {
                    self.look(Look::Board);
                }
                if let Some(at) = self.retry_at
                    && self.now() >= at
                {
                    self.retry_at = None;
                    self.look(Look::Retry);
                }
                if let Some(pid) = self.saver_pid
                    && self.stop_by.is_some_and(|by| Instant::now() >= by)
                {
                    self.stop_by = None;
                    log("the saver didn't stop when asked; killing it");
                    // SAFETY: plain signal to our own child.
                    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                }
            }
            self.publish();
        }
    }

    fn handle(&mut self, msg: Msg) -> Result<()> {
        match msg {
            Msg::Idled(station) => self.look(Look::Station(station)),
            Msg::Looked { generation, look, holds, locked } => {
                self.looked(generation == self.generation, look, holds, locked);
            }
            Msg::Resumed => {
                self.generation += 1;
                self.step(Event::Resumed);
                // Whoever came back may have unlocked the session since.
                if self.model.locked() {
                    self.look(Look::Lock);
                }
            }
            Msg::LockUp => {
                log("the session is locked");
                self.step(Event::LockConfirmed);
            }
            Msg::LockFailed(why) => {
                log(&format!("the lock failed: {why}"));
                self.step(Event::LockFailed { why });
            }
            Msg::Unlocked => self.step(Event::LockSeen { locked: false }),
            Msg::LockAsked => {
                log("logind asked for the lock");
                self.step(Event::LockAsked);
            }
            Msg::Sleep(done) => {
                log("the machine is going to sleep");
                self.sleeping = Some(done);
                self.step(Event::Sleep);
            }
            Msg::OutputAdded => self.step(Event::OutputAdded),
            Msg::PowerFailed => {
                log("the compositor refused to change an output's power");
                self.step(Event::OutputAdded);
            }
            Msg::IdleProbe => {
                let since = self.now().saturating_sub(crate::wayland::PROBE_SECS);
                self.step(Event::Idle { since });
            }
            Msg::WaylandGone(e) => bail!("lost the Wayland connection: {e}"),
            Msg::Pictures(any) => {
                if any != self.pictures {
                    log(if any {
                        "the picture folder has pictures: the picture hacks join the rotation"
                    } else {
                        "no pictures in the picture folder: the picture hacks sit out"
                    });
                    self.pictures = any;
                    self.refresh_rotation();
                }
            }
            Msg::Request(req, reply) => {
                let req = match req {
                    Request::Now => {
                        log("asked: Now");
                        self.look(Look::Now(reply));
                        return Ok(());
                    }
                    Request::Version => {
                        let version = crate::VERSION.to_string();
                        let _ = reply.send(Reply::Version { version });
                        return Ok(());
                    }
                    other => other,
                };
                let done = match &req {
                    Request::Rotation { hack, weight } => Some(self.set_weight(hack, *weight)),
                    Request::Next { hack } => Some(self.set_next(hack.as_deref())),
                    _ => None,
                };
                if let Some(result) = done {
                    let answer = match result {
                        Ok(()) => Reply::Lamp(self.model.lamp()),
                        Err(e) => Reply::Error { error: format!("{e:#}") },
                    };
                    let _ = reply.send(answer);
                    return Ok(());
                }
                let event = match req {
                    Request::Status
                    | Request::Version
                    | Request::Now
                    | Request::Watch
                    | Request::Board
                    | Request::Line
                    | Request::Audition => None,
                    Request::Rotation { .. } | Request::Next { .. } => None,
                    Request::Hold { secs } => Some(Event::Hold { secs }),
                    Request::Extend { secs } => Some(Event::Extend { secs }),
                    Request::Release => Some(Event::Release),
                    Request::Stop => Some(Event::Stop),
                    Request::Toggle { anchor } => {
                        self.look(Look::Board);
                        self.send_board(BoardEvent::Toggle { anchor });
                        None
                    }
                    Request::Show { anchor } => {
                        self.look(Look::Board);
                        self.send_board(BoardEvent::Show { anchor });
                        None
                    }
                    Request::Menu { anchor } => {
                        self.send_board(BoardEvent::Menu { anchor });
                        None
                    }
                };
                if let Some(e) = event {
                    log(&format!("asked: {e:?}"));
                    self.step(e);
                }
                let _ = reply.send(Reply::Lamp(self.model.lamp()));
            }
            Msg::Watch(id, sender) => {
                if sender.send(self.model.lamp().to_line()).is_ok() {
                    self.watchers.push((id, sender));
                }
            }
            Msg::SubscriberGone(id) => {
                self.watchers.retain(|(w, _)| *w != id);
                self.line_watchers.retain(|(w, _)| *w != id);
            }
            Msg::Board(id, sender) => {
                let snap = self.snapshot_line();
                let mut ok = sender.send(snap).is_ok();
                if let Some(p) = self.pending_board.take() {
                    ok &= sender.send(p).is_ok();
                }
                if ok {
                    self.boards.push((id, sender));
                }
            }
            Msg::BoardGone(id) => {
                self.boards.retain(|(b, _)| *b != id);
                self.boards_open.remove(&id);
            }
            Msg::BoardVisible(id, open) => {
                if open {
                    self.boards_open.insert(id);
                    self.look(Look::Board);
                } else {
                    self.boards_open.remove(&id);
                }
            }
            Msg::Feed(feed, lamp) => {
                match lamp {
                    Some(l) => {
                        self.readings.insert(feed, feeds::read(feed, &l));
                    }
                    None => {
                        self.readings.remove(&feed);
                    }
                }
                let desk = feeds::desk(&self.readings, self.cfg.feeds.cheap);
                if desk.cheap != self.desk.cheap {
                    log(&match &desk.cheap {
                        Some(why) => format!("cheap mode: {why}"),
                        None => "full rate again".into(),
                    });
                    self.step(Event::Cheap { why: desk.cheap.clone() });
                }
                self.desk = desk;
            }
            Msg::Audition(on) => {
                log(if on { "audition started" } else { "audition ended" });
                self.step(Event::Audition { on });
            }
            Msg::LineWatch(id, sender) => {
                if sender.send(self.line_update()).is_ok() {
                    self.line_watchers.push((id, sender));
                }
            }
            Msg::SaverExited { pid, status } => {
                if self.saver_pid == Some(pid) {
                    self.saver_pid = None;
                    if let Some(t) = self.saver_started.take() {
                        self.finish_run(t.elapsed().as_secs_f32());
                    }
                    self.stop_by = None;
                    log(&format!("saver exited: {status}"));
                    if std::mem::take(&mut self.start_wanted) {
                        self.start_saver();
                    } else {
                        self.step(Event::SaverExited);
                    }
                }
            }
        }
        Ok(())
    }

    /// Writes how often `id` comes up into the config and takes the new
    /// rotation. A change that would leave no hack in the rotation is
    /// refused before anything is written.
    fn set_weight(&mut self, id: &str, weight: Weight) -> Result<()> {
        if layover_hacks::find(id).is_none() {
            bail!("no hack called `{id}` (`layover hacks` lists them)");
        }
        let path = paths::config_file();
        let (text, cfg) = config_edit::plan_weight(&path, id, weight)?;
        let rotation = layover_hacks::run_order_with(&cfg.saver, self.pictures)
            .map_err(|e| anyhow::anyhow!(e))?;
        config_edit::write(&path, &text)?;
        log(&format!("rotation: {id} {}", weight.as_str()));
        if let Ok(mut c) = self.pictures_cfg.lock() {
            *c = cfg.saver.clone();
        }
        self.cfg.saver = cfg.saver;
        self.next_at %= rotation.len().max(1);
        self.rotation = rotation;
        Ok(())
    }

    /// Take the rotation for what the picture folder has now, keeping the
    /// hack that comes next. Waits for a run to end: the run's order is
    /// counted against the rotation it started from.
    fn refresh_rotation(&mut self) {
        if !self.run.is_empty() {
            return;
        }
        let Ok(rotation) = layover_hacks::run_order_with(&self.cfg.saver, self.pictures) else {
            return;
        };
        if rotation.iter().map(|h| h.id).eq(self.rotation.iter().map(|h| h.id)) {
            return;
        }
        // The next hack that is still in, from where the rotation stood.
        let n = self.rotation.len();
        let next = (0..n)
            .map(|i| self.rotation[(self.next_at + i) % n].id)
            .find_map(|id| rotation.iter().position(|h| h.id == id));
        self.next_at = next.unwrap_or(0);
        self.rotation = rotation;
    }

    /// The order of the next run: the hack you pinned, then the rotation
    /// from where the last run stopped.
    fn upcoming(&self) -> Vec<&'static layover_hacks::Hack> {
        let n = self.rotation.len();
        let mut out: Vec<_> = self.pinned.into_iter().collect();
        out.extend((0..n).map(|i| self.rotation[(self.next_at + i) % n]));
        out
    }

    /// A run ended `elapsed` seconds in: the next one starts after the last
    /// hack it showed, so every hack gets its turn across short runs.
    fn finish_run(&mut self, elapsed: f32) {
        let mut shown = layover_hacks::turns(&self.run, &self.cfg.care, elapsed);
        if !self.run.is_empty() {
            let mut ids: Vec<String> = Vec::new();
            for i in 0..shown {
                let id = self.run[i % self.run.len()].id;
                if ids.last().map(String::as_str) != Some(id) && ids.len() < 12 {
                    ids.push(id.into());
                }
            }
            self.model.attach_run(ids, elapsed as u64);
        }
        if self.pinned.take().is_some() {
            shown = shown.saturating_sub(1);
        }
        if !self.rotation.is_empty() {
            self.next_at = (self.next_at + shown) % self.rotation.len();
        }
        self.run.clear();
        self.refresh_rotation();
    }

    /// Pin `id` to start the next run, or with None skip the hack that
    /// would come next.
    fn set_next(&mut self, id: Option<&str>) -> Result<()> {
        match id {
            Some(id) => {
                let h = layover_hacks::find(id).ok_or_else(|| {
                    anyhow::anyhow!("no hack called `{id}` (`layover hacks` lists them)")
                })?;
                self.pinned = Some(h);
                log(&format!("next run starts with {id}"));
            }
            None => {
                if self.pinned.take().is_none() && !self.rotation.is_empty() {
                    self.next_at = (self.next_at + 1) % self.rotation.len();
                }
            }
        }
        Ok(())
    }

    fn step(&mut self, event: Event) {
        let now = self.now();
        for effect in self.model.step(now, event) {
            self.apply(effect);
        }
        // The lock is up, failed, or was never wanted: the sleep may go on.
        if !self.model.locking()
            && let Some(done) = self.sleeping.take()
        {
            let _ = done.send(());
        }
    }

    fn apply(&mut self, effect: Effect) {
        match effect {
            Effect::StartSaver => self.start_saver(),
            Effect::StopSaver => {
                self.start_wanted = false;
                if let Some(pid) = self.saver_pid {
                    // SAFETY: plain signal to our own child.
                    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
                    self.stop_by.get_or_insert_with(|| Instant::now() + STOP_WAIT);
                }
            }
            Effect::Lock => {
                log("locking");
                crate::locker::start(&self.cfg.line.lock_command, &self.lock_pid, &self.tx);
            }
            Effect::ScreensOff => {
                log("screens off");
                self.power(false);
            }
            Effect::ScreensOn => {
                log("screens on");
                self.power(true);
            }
            Effect::Retry { after } => self.retry_at = Some(self.now() + after),
        }
    }

    fn power(&mut self, on: bool) {
        if self.screens.set(on) {
            return;
        }
        let cmd = if on { &self.cfg.line.wake_command } else { &self.cfg.line.dark_command };
        if cmd.is_empty() {
            if !self.warned_no_power {
                log("can't switch the screens: no output power management and no command set");
                self.warned_no_power = true;
            }
            return;
        }
        spawn_detached(cmd, if on { "wake" } else { "dark" });
    }

    fn start_saver(&mut self) {
        if self.saver_pid.is_some() {
            // The last one is still stopping; its exit starts the next.
            self.start_wanted = true;
            return;
        }
        let (out, err) = crate::log::child_output();
        self.run = self.upcoming();
        let mut cmd = self.exe.command();
        cmd.arg("saver").stdin(Stdio::null()).stdout(out).stderr(err);
        for h in &self.run {
            cmd.args(["--hack", h.id]);
        }
        // SAFETY: prctl only; the saver dies with the daemon.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let pid = child.id();
                log(&format!("saver started (pid {pid})"));
                self.saver_pid = Some(pid);
                self.saver_started = Some(Instant::now());
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let status = match child.wait() {
                        Ok(s) => s.to_string(),
                        Err(e) => e.to_string(),
                    };
                    let _ = tx.send(Msg::SaverExited { pid, status });
                });
            }
            Err(e) => {
                log(&format!("can't start the saver: {e}"));
                self.step(Event::SaverExited);
            }
        }
    }

    fn line_update(&self) -> String {
        let update =
            LineUpdate { rows: self.desk.rows.clone(), cheap: self.model.cheap().is_some() };
        serde_json::to_string(&update).expect("a line update is plain data")
    }

    fn publish(&mut self) {
        if !self.line_watchers.is_empty() {
            let line = self.line_update();
            if line != self.last_line {
                self.line_watchers.retain(|(_, w)| w.send(line.clone()).is_ok());
                self.last_line = line;
            }
        }
        let lamp = self.model.lamp();
        if self.last_lamp.as_ref() != Some(&lamp) {
            let line = lamp.to_line();
            self.watchers.retain(|(_, w)| w.send(line.clone()).is_ok());
            self.last_lamp = Some(lamp);
        }
        if !self.boards.is_empty() {
            let snap = self.snapshot_line();
            if snap != self.last_snapshot {
                self.boards.retain(|(_, b)| b.send(snap.clone()).is_ok());
                self.last_snapshot = snap;
            }
        }
    }

    fn snapshot_line(&self) -> String {
        let started = self.started_wall;
        let clock = move |at: u64| crate::log::clock_at(started + at);
        let hack = self.saver_started.filter(|_| !self.run.is_empty()).map(|t| {
            let (h, _) =
                layover_hacks::showing(&self.run, &self.cfg.care, t.elapsed().as_secs_f32());
            h.name.to_string()
        });
        let up_next = self.upcoming().iter().take(4).map(|h| h.id.to_string()).collect();
        let hacks = layover_hacks::HACKS
            .iter()
            .map(|h| {
                let (about, credit) = layover_core::board::split_about(h.about);
                HackView {
                    id: h.id.into(),
                    name: h.name.into(),
                    about,
                    credit,
                    weight: self.cfg.saver.weight(h.id),
                    kind: layover_hacks::kind(h).into(),
                    wear_key: self.wear_keys.get(h.id).cloned().unwrap_or_default(),
                }
            })
            .collect();
        let midnight = crate::log::midnight_at(started + self.now()) as i64 - started as i64;
        let snapshot = self.model.snapshot(&clock, hack, hacks, up_next, midnight);
        serde_json::to_string(&BoardEvent::Snapshot { snapshot: Box::new(snapshot) })
            .expect("a snapshot is plain data")
    }

    /// Delivers a show or toggle to the drawer, starting it when none is
    /// connected.
    fn send_board(&mut self, ev: BoardEvent) {
        let line = serde_json::to_string(&ev).expect("an event is plain data");
        self.boards.retain(|(_, b)| b.send(line.clone()).is_ok());
        if !self.boards.is_empty() {
            return;
        }
        let show = match ev {
            BoardEvent::Toggle { anchor } | BoardEvent::Show { anchor } => {
                BoardEvent::Show { anchor }
            }
            BoardEvent::Menu { anchor } => BoardEvent::Menu { anchor },
            _ => return,
        };
        self.pending_board = Some(serde_json::to_string(&show).expect("an event is plain data"));
        if self.board_started.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.board_started = Some(Instant::now());
            spawn_board(self.exe.board());
        }
    }
}

/// Starts `layover-board`.
fn spawn_board(bin: PathBuf) {
    let mut cmd = Command::new(&bin);
    cmd.stdin(Stdio::null());
    if let Some(dir) = paths::board_log().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(paths::board_log())
        && let Ok(f2) = f.try_clone()
    {
        cmd.stdout(f).stderr(f2);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            log("drawer started");
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => log(&format!("can't start {}: {e}", bin.display())),
    }
}

fn describe_holds(h: &HoldSnapshot, locked: bool) -> String {
    let mut parts = Vec::new();
    if !h.inhibitors.is_empty() {
        parts.push(format!("inhibitors: {}", h.inhibitors.join(", ")));
    }
    if h.audio {
        parts.push("audio playing".into());
    }
    if h.mic {
        parts.push("mic recording".into());
    }
    if h.on_air {
        parts.push("Logbook on air".into());
    }
    if h.meeting_soon {
        parts.push("meeting soon".into());
    }
    if locked {
        parts.push("locked".into());
    }
    if parts.is_empty() { String::new() } else { format!(" ({})", parts.join("; ")) }
}

/// Run a program and forget it, in its own session.
fn spawn_detached(cmd: &[String], what: &str) {
    let Some((prog, args)) = cmd.split_first() else { return };
    let path = crate::feeds::resolve(prog).unwrap_or_else(|| prog.into());
    let mut c = Command::new(path);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid only.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match c.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => log(&format!("can't run the {what} command `{prog}`: {e}")),
    }
}

/// Where Hyprland's request socket is, for a session it runs.
pub(crate) fn hyprland_socket() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
    Some(std::path::Path::new(&runtime).join("hypr").join(sig).join(".socket.sock"))
}

/// Ask Hyprland's socket. None when not under Hyprland or it doesn't answer
/// within 2 seconds.
pub(crate) fn hyprland_request(req: &str) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut s = UnixStream::connect(hyprland_socket()?).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    s.write_all(req.as_bytes()).ok()?;
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        s.set_read_timeout(Some(left)).ok()?;
        match s.read(&mut buf).ok()? {
            0 => return String::from_utf8(out).ok(),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// A program's stdout, or None if it is missing, fails or takes over 3 s.
pub(crate) fn command_output(prog: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // A descendant can keep stdout open after the program ends, so the
    // reader is waited for no longer than the program.
    let (tx, text) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let left = deadline.saturating_duration_since(Instant::now());
                return text.recv_timeout(left.max(Duration::from_millis(100))).ok();
            }
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Looks at the picture folder on a thread of its own: it may be a share,
/// and a slow or absent one must never hold up the idle line.
fn watch_pictures(
    cfg: std::sync::Arc<std::sync::Mutex<layover_core::config::Saver>>,
    tx: Sender<Msg>,
) {
    std::thread::spawn(move || {
        loop {
            let saver = match cfg.lock() {
                Ok(c) => c.clone(),
                Err(_) => return,
            };
            let any = layover_hacks::pictures::available(&saver);
            if tx.send(Msg::Pictures(any)).is_err() {
                return;
            }
            std::thread::sleep(if any { PICTURES_EVERY } else { PICTURES_RETRY });
        }
    });
}

fn spawn_listener(listener: UnixListener, tx: Sender<Msg>) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let _ = serve_client(stream, tx);
            });
        }
    });
}

fn serve_client(stream: UnixStream, tx: Sender<Msg>) -> Result<()> {
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line?;
        let req: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let reply = Reply::Error { error: format!("not a request: {e}") };
                writeln!(writer, "{}", serde_json::to_string(&reply)?)?;
                continue;
            }
        };
        if req == Request::Watch || req == Request::Board || req == Request::Line {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (wtx, wrx) = mpsc::channel();
            let board = req == Request::Board;
            tx.send(match req {
                Request::Watch => Msg::Watch(id, wtx),
                Request::Line => Msg::LineWatch(id, wtx),
                _ => Msg::Board(id, wtx),
            })?;
            // A subscriber that closed its socket must go at once: a toggle
            // handed to a drawer that left would be lost until a write
            // failed, and a line that never changes is never written.
            let probe = BufReader::new(writer.try_clone()?);
            let gone = tx.clone();
            std::thread::spawn(move || {
                for line in probe.lines() {
                    let Ok(line) = line else { break };
                    // The drawer says when it opens and closes on the same
                    // socket: `{"visible":true}`.
                    if board
                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
                        && let Some(open) = v.get("visible").and_then(|o| o.as_bool())
                    {
                        let _ = gone.send(Msg::BoardVisible(id, open));
                    }
                }
                let _ = gone.send(if board { Msg::BoardGone(id) } else { Msg::SubscriberGone(id) });
            });
            writer.set_write_timeout(Some(WRITE_WAIT))?;
            for lamp in wrx {
                if writeln!(writer, "{lamp}").and_then(|()| writer.flush()).is_err() {
                    break;
                }
            }
            // Ends the reader above too.
            let _ = writer.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
        if req == Request::Audition {
            // Held until the audition's connection closes.
            tx.send(Msg::Audition(true))?;
            let mut buf = [0u8; 64];
            let mut r = writer.try_clone()?;
            while matches!(r.read(&mut buf), Ok(n) if n > 0) {}
            tx.send(Msg::Audition(false))?;
            return Ok(());
        }
        let (rtx, rrx) = mpsc::channel();
        tx.send(Msg::Request(req, rtx))?;
        let reply = rrx.recv_timeout(Duration::from_secs(10))?;
        writeln!(writer, "{}", serde_json::to_string(&reply)?)?;
    }
    Ok(())
}
