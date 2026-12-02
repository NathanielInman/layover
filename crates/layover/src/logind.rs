//! logind on the system bus: the session locks before the machine sleeps
//! (a delay inhibitor holds the sleep until the lock is up) and when
//! something asks for it with `loginctl lock-session`. Everything runs on
//! its own threads; without logind it says so once and does nothing.

use crate::daemon::Msg;
use crate::log::log;
use anyhow::Result;
use futures_core::Stream;
use layover_core::config::{Config, LockAt};
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;
use zbus::message::Type;
use zbus::{Connection, MatchRule, Message, MessageStream, OwnedFd, wire::OwnedObjectPath};

const BUS: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

/// How long the sleep waits for the lock. logind goes ahead by itself after
/// 5 seconds (`InhibitDelayMaxSec`).
const LOCK_WAIT: Duration = Duration::from_secs(4);
/// How long to wait before looking for logind again.
const AGAIN: Duration = Duration::from_secs(60);

pub fn start(cfg: &Config, tx: Sender<Msg>) {
    // A lock command that itself asks logind would answer its own question.
    let asks_logind =
        cfg.line.lock_command.iter().any(|a| a.rsplit('/').next() == Some("loginctl"));
    if !asks_logind && !cfg.line.lock_command.is_empty() {
        keep("session", tx.clone(), watch_session);
    }
    if cfg.line.lock_before_sleep && cfg.line.lock != LockAt::Off {
        keep("sleep", tx, watch_sleep);
    }
}

/// Runs `watch` on its own thread, again and again, and logs the first time
/// it can't.
fn keep(name: &'static str, tx: Sender<Msg>, watch: fn(&Sender<Msg>) -> Result<()>) {
    let _ = std::thread::Builder::new().name(format!("logind-{name}")).spawn(move || {
        let mut told = false;
        loop {
            match watch(&tx) {
                // The daemon is gone.
                Ok(()) => return,
                Err(e) if !told => {
                    told = true;
                    log(&format!("logind ({name}): {e:#}; looking again every minute"));
                }
                Err(_) => {}
            }
            std::thread::sleep(AGAIN);
        }
    });
}

fn connect() -> Result<Connection> {
    Ok(zbus::block_on(
        zbus::connection::Builder::system().method_timeout(Duration::from_secs(3)).build(),
    )?)
}

/// A match rule's signals as a blocking iterator.
struct Signals(MessageStream);

impl Iterator for Signals {
    type Item = zbus::Result<Message>;
    fn next(&mut self) -> Option<Self::Item> {
        let stream = &mut self.0;
        zbus::block_on(std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)))
    }
}

fn signals(conn: &Connection, path: &str, interface: &str, member: &str) -> Result<Signals> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BUS)
        .interface(interface.to_string())
        .member(member.to_string())
        .path(path.to_string())
        .build()?;
    Ok(Signals(zbus::block_on(MessageStream::for_match_rule(rule, conn, NonZeroUsize::new(8)))?))
}

/// The session this daemon belongs to. A user service has no session of its
/// own, so it takes the one the user's desktop runs in.
fn session_path(conn: &Connection) -> Result<String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID") {
        let m =
            zbus::block_on(conn.call_method(Some(BUS), PATH, Some(MANAGER), "GetSession", &(id,)));
        if let Ok(m) = m {
            return Ok(m.body().deserialize::<OwnedObjectPath>()?.to_string());
        }
    }
    // SAFETY: getuid can't fail.
    let uid = unsafe { libc::getuid() };
    let m = zbus::block_on(conn.call_method(Some(BUS), PATH, Some(MANAGER), "GetUser", &(uid,)))?;
    let user = m.body().deserialize::<OwnedObjectPath>()?.to_string();
    let m = zbus::block_on(conn.call_method(
        Some(BUS),
        user.as_str(),
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.freedesktop.login1.User", "Display"),
    ))?;
    let display: zbus::OwnedVariant = m.body().deserialize()?;
    let (_, path): (String, OwnedObjectPath) = display.try_into()?;
    anyhow::ensure!(path.as_str() != "/", "this user has no graphical session");
    Ok(path.to_string())
}

/// `loginctl lock-session`, a power menu or a lid switch set to lock.
fn watch_session(tx: &Sender<Msg>) -> Result<()> {
    let conn = connect()?;
    let path = session_path(&conn)?;
    for msg in signals(&conn, &path, SESSION, "Lock")? {
        if msg.is_ok() && tx.send(Msg::LockAsked).is_err() {
            return Ok(());
        }
    }
    anyhow::bail!("lost the system bus")
}

fn inhibit(conn: &Connection) -> Result<OwnedFd> {
    let m = zbus::block_on(conn.call_method(
        Some(BUS),
        PATH,
        Some(MANAGER),
        "Inhibit",
        &("sleep", "Layover", "locks the session first", "delay"),
    ))?;
    Ok(m.body().deserialize()?)
}

fn watch_sleep(tx: &Sender<Msg>) -> Result<()> {
    let conn = connect()?;
    // Subscribed before the inhibitor, so no sleep falls between them.
    let sleeps = signals(&conn, PATH, MANAGER, "PrepareForSleep")?;
    let mut held = Some(inhibit(&conn)?);
    for msg in sleeps {
        let Ok(going) = msg?.body().deserialize::<bool>() else { continue };
        if going {
            let (done, wait) = mpsc::channel();
            if tx.send(Msg::Sleep(done)).is_err() {
                return Ok(());
            }
            let _ = wait.recv_timeout(LOCK_WAIT);
            // Closing the inhibitor lets the machine sleep.
            drop(held.take());
        } else if held.is_none() {
            held = Some(inhibit(&conn)?);
        }
    }
    anyhow::bail!("lost the system bus")
}

/// Whether logind answers, for `layover doctor`.
pub fn check() -> Result<()> {
    session_path(&connect()?).map(|_| ())
}
