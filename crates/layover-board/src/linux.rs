//! Startup: the shared look, the daemon subscription, and file watches that
//! take Layover's config and wear numbers again when they change.

use crate::drawer::{Drawer, Msg};
use gtk::prelude::*;
use gtk::{gio, glib};
use layover_core::board::BoardEvent;
use layover_core::config::Config;
use layover_core::paths;
use layover_core::protocol::{Reply, Request};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

/// Layover's own widgets, over bar-anchor's shared look.
const APP_CSS: &str = include_str!("style.css");

thread_local! {
    static WATCHES: RefCell<Vec<gio::FileMonitor>> = const { RefCell::new(Vec::new()) };
}

pub fn load_config() -> Config {
    Config::load(&paths::config_file()).unwrap_or_default()
}

/// The drawer's font from `theme.font`, else the shared look's.
pub fn apply_font(cfg: &Config) {
    bar_anchor::look::set_font(cfg.theme.font.as_deref());
}

fn watch(path: std::path::PathBuf, on_change: impl Fn() + 'static) {
    let file = gio::File::for_path(&path);
    if let Ok(m) = file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
        m.connect_changed(move |_, _, _, ev| {
            if matches!(
                ev,
                gio::FileMonitorEvent::ChangesDoneHint
                    | gio::FileMonitorEvent::Created
                    | gio::FileMonitorEvent::Deleted
            ) {
                on_change();
            }
        });
        WATCHES.with(|w| w.borrow_mut().push(m));
    }
}

/// How long the daemon gets to take or answer a line.
const ANSWER: Duration = Duration::from_secs(6);
/// What the drawer says while there is no daemon.
pub const NOT_RUNNING: &str = "Layover's daemon isn't running.";

/// Where the drawer tells the daemon it opened or closed, while connected.
static VISIBLE: Mutex<Option<mpsc::Sender<bool>>> = Mutex::new(None);
/// Whether the drawer is open, for a daemon that connects later.
static OPEN: AtomicBool = AtomicBool::new(false);

/// Tells the daemon the drawer opened or closed, so it reads the holds
/// only while someone looks. Only hands it to the writer's thread.
pub fn tell_visible(open: bool) {
    OPEN.store(open, Ordering::SeqCst);
    if let Ok(v) = VISIBLE.lock()
        && let Some(tx) = v.as_ref()
    {
        let _ = tx.send(open);
    }
}

/// Writes `{"visible":..}` lines on a connection's own thread.
fn write_visible(mut s: UnixStream) {
    let (tx, rx) = mpsc::channel();
    if let Ok(mut v) = VISIBLE.lock() {
        *v = Some(tx);
    }
    std::thread::spawn(move || {
        if OPEN.load(Ordering::SeqCst) && writeln!(s, "{{\"visible\":true}}").is_err() {
            return;
        }
        while let Ok(open) = rx.recv() {
            if writeln!(s, "{{\"visible\":{open}}}").is_err() {
                return;
            }
        }
    });
}

/// Keeps a subscription to the daemon open, reconnecting forever, and says
/// when it ends.
fn connection(tx: async_channel::Sender<Msg>) {
    loop {
        if let Ok(mut s) = UnixStream::connect(paths::socket())
            && s.set_write_timeout(Some(ANSWER)).is_ok()
            && writeln!(s, "{{\"cmd\":\"board\"}}").is_ok()
        {
            if let Ok(w) = s.try_clone() {
                write_visible(w);
            }
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<BoardEvent>(&line) {
                    Ok(ev) => {
                        if tx.send_blocking(Msg::Event(ev)).is_err() {
                            return;
                        }
                    }
                    Err(e) => eprintln!("layover-board: not an event: {e}"),
                }
            }
            if let Ok(mut v) = VISIBLE.lock() {
                *v = None;
            }
            if tx.send_blocking(Msg::Disconnected).is_err() {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(800));
    }
}

/// One request and its answer: the daemon's own words when it refuses.
fn ask(req: &Request) -> Result<(), String> {
    let mut s = UnixStream::connect(paths::socket()).map_err(|_| NOT_RUNNING.to_string())?;
    let mut talk = || -> std::io::Result<String> {
        s.set_read_timeout(Some(ANSWER))?;
        s.set_write_timeout(Some(ANSWER))?;
        writeln!(s, "{}", serde_json::to_string(req)?)?;
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line)?;
        Ok(line)
    };
    let line = talk().map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
            "Layover's daemon isn't answering.".to_string()
        }
        _ => format!("Couldn't reach Layover's daemon: {e}"),
    })?;
    if line.is_empty() {
        return Err("Layover's daemon closed without an answer.".into());
    }
    match serde_json::from_str::<Reply>(&line) {
        Ok(Reply::Lamp(_) | Reply::Version { .. }) => Ok(()),
        Ok(Reply::Error { error }) => Err(error),
        Err(e) => Err(format!("The daemon's answer isn't a reply: {e}")),
    }
}

type Asked = (Request, async_channel::Sender<Result<(), String>>);

/// Queues one request on the requests thread, which sends them in order,
/// and returns where its answer comes.
pub fn request(req: Request) -> async_channel::Receiver<Result<(), String>> {
    static QUEUE: OnceLock<mpsc::Sender<Asked>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Asked>();
        std::thread::spawn(move || {
            for (req, answer) in rx {
                let _ = answer.send_blocking(ask(&req));
            }
        });
        tx
    });
    let (tx, rx) = async_channel::bounded(1);
    let _ = queue.send((req, tx));
    rx
}

pub fn main() -> glib::ExitCode {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("layover-board {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    let app = gtk::Application::builder()
        .application_id("io.github.nathanielinman.Layover")
        // The daemon decides when a drawer starts; a second one (a dev build)
        // must not hand itself to the first over D-Bus.
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    // `--shot <png> <snapshot.json> [now|hacks|hacks-list|sheet:<id>|history|menu]`:
    // draws the panel for
    // a saved snapshot into a PNG and exits, without a layer surface.
    let args: Vec<String> = std::env::args().collect();
    let shot = args.iter().position(|a| a == "--shot").map(|i| args[i + 1..].to_vec());
    let built = std::rc::Rc::new(std::cell::Cell::new(false));
    app.connect_activate(move |app| {
        if built.replace(true) {
            return;
        }
        if shot.is_none() && !gtk4_layer_shell::is_supported() {
            eprintln!("layover-board: this compositor does not support wlr-layer-shell");
        }
        let (tx, rx) = async_channel::unbounded::<Msg>();
        // One drawer open at a time across the apps: another app's drawer
        // opening closes this one.
        let drawers = {
            let tx = tx.clone();
            bar_anchor::drawers::listen("layover", move || {
                let _ = tx.send_blocking(Msg::OtherDrawerOpened);
            })
            .inspect_err(|e| eprintln!("layover-board: {e}"))
            .ok()
        };
        let drawer = Drawer::new(app, tx.clone(), shot.is_none());
        bar_anchor::look::install(&drawer.window, "layover", APP_CSS, Some(paths::style_file()));
        apply_font(&drawer.cfg.borrow());
        if let Some(a) = &shot {
            let out = a.first().cloned().unwrap_or_else(|| "layover-board.png".into());
            let snap = a
                .get(1)
                .and_then(|f| std::fs::read_to_string(f).ok())
                .and_then(|t| serde_json::from_str(&t).ok());
            drawer.shoot(out, snap, a.get(2).cloned(), app.clone());
            return;
        }
        for path in [paths::config_file(), paths::wear_cache()] {
            let tx = tx.clone();
            watch(path, move || {
                let _ = tx.send_blocking(Msg::Reload);
            });
        }
        {
            let tx = tx.clone();
            let index = layover_core::thumbs::ThumbIndex::path(&paths::thumbs_dir());
            watch(index, move || {
                let _ = tx.send_blocking(Msg::ThumbsChanged);
            });
        }
        std::mem::forget(app.hold());
        std::thread::spawn(move || connection(tx));
        glib::spawn_future_local(async move {
            let _drawers = drawers;
            while let Ok(msg) = rx.recv().await {
                drawer.handle(msg);
            }
        });
    });
    app.run_with_args::<&str>(&[])
}
