//! Reads what holds the line and whether the session is locked, on a thread
//! of its own: `pactl` and Hyprland can hang, and the daemon's loop must not
//! wait for them.

use crate::daemon::{Msg, command_output, hyprland_request};
use crate::log::log;
use layover_core::config::{AudioHold, Config};
use layover_core::holds::{self, HoldSnapshot, Outage};
use layover_core::protocol::Reply;
use layover_core::state::Station;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};

/// Why the daemon wants to know.
pub enum Look {
    /// A station was reached.
    Station(Station),
    /// A held station is due another look.
    Retry,
    /// A drawer is open.
    Board,
    /// Only whether the session is locked.
    Lock,
    /// `layover now`, answered once the lock is known.
    Now(Sender<Reply>),
}

impl Look {
    fn wants_holds(&self) -> bool {
        !matches!(self, Look::Lock | Look::Now(_))
    }
}

/// Starts the thread. `generation` goes back with each answer, so one that
/// was asked before input came back can be told from a fresh one.
pub fn start(cfg: &Config, lock_pid: Arc<AtomicU32>, tx: Sender<Msg>) -> Sender<(u64, Look)> {
    let (ask, asked) = mpsc::channel::<(u64, Look)>();
    let cfg = cfg.clone();
    let _ = std::thread::Builder::new().name("looker".into()).spawn(move || {
        let mut hyprland = Outage::default();
        let mut pactl = Outage::default();
        for (generation, look) in asked {
            let holds = look.wants_holds().then(|| read(&cfg, &mut hyprland, &mut pactl));
            let locked = session_locked(&cfg.line.lock_command, &lock_pid);
            if tx.send(Msg::Looked { generation, look, holds, locked }).is_err() {
                return;
            }
        }
    });
    ask
}

fn read(cfg: &Config, hyprland: &mut Outage, pactl: &mut Outage) -> HoldSnapshot {
    let mut h = HoldSnapshot::default();
    if cfg.holds.inhibitors && hyprland_here() {
        let read = hyprland_request("j/clients")
            .and_then(|json| holds::inhibiting_classes(&json, &cfg.holds.ignore).ok());
        if hyprland.read(read.is_some()) {
            h.unreadable = Some("Hyprland".into());
        }
        if hyprland.began() {
            log("Hyprland didn't say which windows keep the screen on");
        }
        h.inhibitors = read.unwrap_or_default();
    }
    let wants_audio = cfg.holds.audio != AudioHold::Off;
    if (wants_audio || cfg.holds.mic) && crate::feeds::resolve("pactl").is_some() {
        let list = |what: &str| command_output("pactl", &["-f", "json", "list", what]);
        let audio = if wants_audio {
            list("sink-inputs").and_then(|j| holds::audio_playing(&j).ok())
        } else {
            Some(false)
        };
        // A sound server that just failed to answer would only hang again.
        let mic = match (cfg.holds.mic, audio) {
            (true, Some(_)) => list("source-outputs").and_then(|j| holds::mic_recording(&j).ok()),
            (true, None) => None,
            (false, _) => Some(false),
        };
        if pactl.read(audio.is_some() && mic.is_some()) {
            h.unreadable = Some("The sound server".into());
        }
        if pactl.began() {
            log("pactl didn't say what is playing or recording");
        }
        h.audio = audio.unwrap_or(false);
        h.mic = mic.unwrap_or(false);
    }
    h
}

/// Whether this session runs under Hyprland with its socket in place.
pub fn hyprland_here() -> bool {
    crate::daemon::hyprland_socket().is_some_and(|p| p.exists())
}

/// Whether the session is locked: the compositor's word when it gives one,
/// else whether the lock this daemon started, or one of the same name, runs.
pub fn session_locked(lock_command: &[String], lock_pid: &AtomicU32) -> bool {
    compositor_locked()
        .unwrap_or_else(|| lock_pid.load(Ordering::Relaxed) != 0 || lock_running(lock_command))
}

/// Whether the compositor says the session is locked, when it can.
pub fn compositor_locked() -> Option<bool> {
    holds::session_locked(&hyprland_request("j/locked")?)
}

/// Whether the lock program is running, by process name.
fn lock_running(lock_command: &[String]) -> bool {
    let Some(prog) = lock_command.first() else { return false };
    let name = std::path::Path::new(prog).file_name().and_then(|n| n.to_str()).unwrap_or(prog);
    let comm: String = name.chars().take(15).collect();
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == comm)
    })
}
