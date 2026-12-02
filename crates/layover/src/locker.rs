//! Runs the lock command and watches how it goes. The lock counts as up once
//! the compositor says the session is locked, or, where it can't say, once
//! the program has stayed up for a moment. One that exits early, or crashes
//! later, is reported as a failure.

use crate::daemon::Msg;
use crate::log::log;
use crate::looker::compositor_locked;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(100);
/// A lock program that has run this long is up, where the compositor can't
/// say whether the session is locked.
const UP_AFTER: Duration = Duration::from_secs(2);
/// Where the compositor can say: how long the program gets to lock.
const LOCKS_WITHIN: Duration = Duration::from_secs(10);
/// How long a command that only asks for the lock (and exits 0) gets.
const ASKED_WITHIN: Duration = Duration::from_secs(3);

/// How one look at a starting lock reads.
#[derive(Debug, PartialEq)]
enum Verdict {
    Wait,
    Up,
    Failed(String),
}

/// What to make of a lock `age` after it was started: whether its program
/// has exited (and well), and what the compositor says.
fn verdict(
    prog: &str,
    age: Duration,
    exited: Option<(bool, String)>,
    compositor: Option<bool>,
) -> Verdict {
    match (exited, compositor) {
        (_, Some(true)) => Verdict::Up,
        (Some((false, how)), _) => Verdict::Failed(format!("`{prog}` ended with {how}")),
        // It exited well and nothing can say more: it asked something else.
        (Some((true, _)), None) => Verdict::Up,
        (Some((true, _)), Some(false)) if age < ASKED_WITHIN => Verdict::Wait,
        (Some((true, _)), Some(false)) => {
            Verdict::Failed(format!("`{prog}` ended and the session is not locked"))
        }
        (None, None) if age >= UP_AFTER => Verdict::Up,
        (None, Some(false)) if age >= LOCKS_WITHIN => {
            Verdict::Failed(format!("`{prog}` is running but the session is not locked"))
        }
        (None, _) => Verdict::Wait,
    }
}

/// Starts the lock, unless the one started before still runs: that one is
/// still being watched. No death signal (a lock must outlive the daemon) and
/// its own session.
pub fn start(cmd: &[String], pid: &Arc<AtomicU32>, tx: &Sender<Msg>) {
    let Some((prog, args)) = cmd.split_first() else { return };
    if pid.load(Ordering::Relaxed) != 0 {
        log("the lock command is still running");
        return;
    }
    let path = crate::feeds::resolve(prog).unwrap_or_else(|| prog.into());
    let mut c = Command::new(path);
    let (out, err) = crate::log::child_output();
    c.args(args).stdin(Stdio::null()).stdout(out).stderr(err);
    // SAFETY: setsid only.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match c.spawn() {
        Ok(child) => {
            pid.store(child.id(), Ordering::Relaxed);
            let (prog, pid, tx) = (prog.clone(), pid.clone(), tx.clone());
            std::thread::spawn(move || watch(&prog, child, &pid, &tx));
        }
        Err(e) => {
            let _ = tx.send(Msg::LockFailed(format!("`{prog}` can't run: {e}")));
        }
    }
}

fn watch(prog: &str, mut child: Child, pid: &AtomicU32, tx: &Sender<Msg>) {
    let started = Instant::now();
    let mut exited: Option<(bool, String)> = None;
    let mut told = false;
    loop {
        if exited.is_none()
            && let Ok(Some(status)) = child.try_wait()
        {
            pid.store(0, Ordering::Relaxed);
            exited = Some(ended(status));
        }
        match verdict(prog, started.elapsed(), exited.clone(), compositor_locked()) {
            Verdict::Up => break,
            Verdict::Failed(why) => {
                // A program that still runs may lock yet: keep watching it,
                // and say so once.
                if !told {
                    told = true;
                    let _ = tx.send(Msg::LockFailed(why));
                }
                if exited.is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            Verdict::Wait => {}
        }
        std::thread::sleep(POLL);
    }
    let _ = tx.send(Msg::LockUp);
    if exited.is_some() {
        return;
    }
    let status = child.wait();
    pid.store(0, Ordering::Relaxed);
    let (well, how) = status.map(ended).unwrap_or_else(|e| (false, e.to_string()));
    // The compositor lets go of the lock a moment after its client ends.
    std::thread::sleep(Duration::from_millis(300));
    let _ = tx.send(match (well, compositor_locked()) {
        (_, Some(false)) | (true, None) => Msg::Unlocked,
        (true, Some(true)) => return,
        (false, _) => Msg::LockFailed(format!("`{prog}` ended with {how}")),
    });
}

fn ended(s: ExitStatus) -> (bool, String) {
    (s.success(), s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn at(secs: u32, exited: Option<bool>, compositor: Option<bool>) -> Verdict {
        verdict("lk", S * secs, exited.map(|ok| (ok, "exit status: 1".into())), compositor)
    }

    #[test]
    fn the_compositor_has_the_last_word() {
        assert_eq!(at(0, None, Some(true)), Verdict::Up);
        // Another lock already holds the session, so this one gave up.
        assert_eq!(at(0, Some(false), Some(true)), Verdict::Up);
        assert_eq!(at(5, None, Some(false)), Verdict::Wait);
        assert!(matches!(at(10, None, Some(false)), Verdict::Failed(_)));
    }

    #[test]
    fn an_early_exit_is_a_failure() {
        assert!(matches!(at(0, Some(false), Some(false)), Verdict::Failed(_)));
        assert!(matches!(at(0, Some(false), None), Verdict::Failed(_)));
        // `loginctl lock-session` exits 0 and something else locks.
        assert_eq!(at(1, Some(true), Some(false)), Verdict::Wait);
        assert!(matches!(at(3, Some(true), Some(false)), Verdict::Failed(_)));
        assert_eq!(at(0, Some(true), None), Verdict::Up);
    }

    #[test]
    fn without_a_compositors_word_staying_up_counts() {
        assert_eq!(at(1, None, None), Verdict::Wait);
        assert_eq!(at(2, None, None), Verdict::Up);
    }

    #[test]
    fn a_command_that_is_not_there_is_reported() {
        let (tx, rx) = std::sync::mpsc::channel();
        start(&["/nonexistent/lock".into()], &Arc::new(AtomicU32::new(0)), &tx);
        assert!(matches!(rx.recv().unwrap(), Msg::LockFailed(w) if w.contains("can't run")));
    }
}
