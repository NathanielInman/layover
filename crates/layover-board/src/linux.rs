//! Startup through bar-anchor's `boot`: the shared look, the daemon
//! subscription (`link`) with the drawer's presence on the same socket, and
//! watches that take Layover's config, wear numbers and thumbnails again
//! when they change.

use crate::drawer::{Board, Msg};
use bar_anchor::boot;
use bar_anchor::drawer::Presence;
use bar_anchor::link;
use gtk::glib;
use gtk::prelude::*;
use layover_core::board::BoardEvent;
use layover_core::config::Config;
use layover_core::paths;
use layover_core::protocol::{Reply, Request};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

/// Layover's own widgets, over bar-anchor's shared look.
const APP_CSS: &str = include_str!("style.css");

pub fn load_config() -> Config {
    Config::load(&paths::config_file()).unwrap_or_default()
}

/// The drawer's font from `theme.font`, else the shared look's.
pub fn apply_font(cfg: &Config) {
    bar_anchor::look::set_font(cfg.theme.font.as_deref());
}

/// How long the daemon gets to take or answer a line.
const ANSWER: Duration = Duration::from_secs(6);
/// What the drawer says while there is no daemon.
pub const NOT_RUNNING: &str = "Layover's daemon isn't running.";

/// The write half of the daemon subscription, while it is up: the daemon
/// hears `{"visible":..}` on the socket the drawer subscribed on, so it
/// reads the holds only while someone looks.
static WRITER: Mutex<Option<UnixStream>> = Mutex::new(None);

/// Subscribes to the daemon, as `link::connect_unix` does, and keeps a
/// write half for the drawer's presence.
fn subscribe() -> std::io::Result<Box<dyn BufRead + Send>> {
    let mut s = UnixStream::connect(paths::socket())?;
    s.set_write_timeout(Some(ANSWER))?;
    writeln!(s, "{}", serde_json::to_string(&Request::Board)?)?;
    let w = s.try_clone()?;
    if let Ok(mut slot) = WRITER.lock() {
        *slot = Some(w);
    }
    Ok(Box::new(BufReader::new(s)))
}

/// Tells the daemon whether the drawer is open, on `Presence`'s thread.
fn tell_visible(open: bool) {
    let Ok(mut slot) = WRITER.lock() else { return };
    if let Some(s) = slot.as_mut()
        && writeln!(s, "{{\"visible\":{open}}}").is_err()
    {
        *slot = None;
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
    if boot::version_flag("layover-board", env!("CARGO_PKG_VERSION")) {
        return glib::ExitCode::SUCCESS;
    }
    let app = boot::application("io.github.nathanielinman.Layover");
    // `--shot <png> <snapshot.json> [now|hacks|hacks-list|sheet:<id>|history|menu]`:
    // draws the panel for a saved snapshot into a PNG and exits, without a
    // layer surface.
    let args: Vec<String> = std::env::args().collect();
    let shot = args.iter().position(|a| a == "--shot").map(|i| args[i + 1..].to_vec());
    boot::on_activate_once(&app, move |app| {
        if shot.is_none() && !bar_anchor::drawer::layer_shell_available() {
            eprintln!("layover-board: this compositor does not support wlr-layer-shell");
        }
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let board = Board::new(app, tx.clone(), shot.is_none());
        bar_anchor::look::install(board.window(), "layover", APP_CSS, Some(paths::style_file()));
        apply_font(&board.cfg.borrow());
        if let Some(a) = &shot {
            let out = a.first().cloned().unwrap_or_else(|| "layover-board.png".into());
            let snap = a
                .get(1)
                .and_then(|f| std::fs::read_to_string(f).ok())
                .and_then(|t| serde_json::from_str(&t).ok());
            board.shoot(out.into(), snap, a.get(2).cloned(), app.clone());
            return;
        }
        // One drawer open at a time across the apps: another app's drawer
        // opening closes this one.
        let drawers = boot::join_drawers("layover", &tx, || Msg::OtherDrawerOpened);
        {
            let (drawer, app) = (board.drawer.clone(), app.clone());
            boot::on_terminate(move || drawer.quit(&app));
        }
        board.drawer.set_presence(Presence::new(tell_visible));
        let reload = {
            let tx = tx.clone();
            boot::watch_files([paths::config_file(), paths::wear_cache()], move || {
                let _ = tx.send_blocking(Msg::Reload);
            })
        };
        let thumbs = {
            let tx = tx.clone();
            let index = layover_core::thumbs::ThumbIndex::path(&paths::thumbs_dir());
            boot::watch_files([index], move || {
                let _ = tx.send_blocking(Msg::ThumbsChanged);
            })
        };
        link::follow(
            "layover-board",
            subscribe,
            |line| serde_json::from_str::<BoardEvent>(line).ok(),
            move |l| {
                if matches!(l, link::Link::Down)
                    && let Ok(mut slot) = WRITER.lock()
                {
                    *slot = None;
                }
                tx.send_blocking(Msg::Link(l)).is_ok()
            },
        );
        boot::run_loop(rx, (drawers, reload, thumbs), move |msg| board.handle(msg));
    });
    app.run_with_args::<&str>(&[])
}
