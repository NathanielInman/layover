//! `layover thumbs` and `layover wear` in the background: each runs as a
//! child at low priority, sends its output a line at a time, stops when
//! asked and dies with the drawer.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// How little a job may get in the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// Someone waits for it: after everything else, but it gets a share.
    Nice,
    /// Nobody waits for it: only a processor and a disk nobody else wants.
    Idle,
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Exited {
        code: i32,
        /// The last thing it said on stderr.
        said: String,
    },
    /// A signal ended it, and not one of ours.
    Killed,
    Cancelled,
    /// It never started, with why.
    NotStarted(String),
}

#[derive(Clone, Default)]
pub struct Job {
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
}

impl Job {
    /// Starts `program` and returns at once. `line` gets each line of its
    /// stdout and `done` how it ended, both on the job's own thread.
    pub fn start(
        program: OsString,
        args: Vec<String>,
        pace: Pace,
        line: impl Fn(String) + Send + 'static,
        done: impl FnOnce(Outcome) + Send + 'static,
    ) -> Job {
        let job = Job::default();
        let mine = job.clone();
        // The kernel sends the parent-death signal when the *thread* that
        // started the child ends, so this thread stays until the child does.
        std::thread::spawn(move || done(mine.run(program, args, pace, line)));
        job
    }

    /// Ends the child; `done` hears `Outcome::Cancelled`.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut c) = self.child.lock()
            && let Some(c) = c.as_mut()
        {
            let _ = c.kill();
        }
    }

    fn run(
        &self,
        program: OsString,
        args: Vec<String>,
        pace: Pace,
        line: impl Fn(String),
    ) -> Outcome {
        let mut cmd = Command::new(program);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let drawer = std::process::id() as libc::pid_t;
        // SAFETY: system calls only, between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                settle(pace);
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong);
                // The drawer may have died before the line above.
                if libc::getppid() != drawer {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        let (stdout, stderr) = {
            let Ok(mut slot) = self.child.lock() else { return Outcome::Cancelled };
            if self.cancelled.load(Ordering::SeqCst) {
                return Outcome::Cancelled;
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => return Outcome::NotStarted(e.to_string()),
            };
            let pipes = (child.stdout.take(), child.stderr.take());
            *slot = Some(child);
            pipes
        };
        // Both pipes are read at once: a full one would stall the child.
        let said = std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(mut e) = stderr {
                let _ = e.read_to_end(&mut text);
            }
            let text = String::from_utf8_lossy(&text);
            text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().to_string()
        });
        if let Some(o) = stdout {
            for l in BufReader::new(o).lines().map_while(Result::ok) {
                line(l);
            }
        }
        let said = said.join().unwrap_or_default();
        let child = self.child.lock().ok().and_then(|mut c| c.take());
        let status = child.map(|mut c| c.wait());
        if self.cancelled.load(Ordering::SeqCst) {
            return Outcome::Cancelled;
        }
        match status {
            Some(Ok(s)) => match s.code() {
                Some(code) => Outcome::Exited { code, said },
                None => Outcome::Killed,
            },
            Some(Err(e)) => Outcome::NotStarted(e.to_string()),
            None => Outcome::Killed,
        }
    }
}

/// Lowers this process's share of the processor and the disk. The GPU has no
/// such knob: `layover thumbs --gentle` pauses between hacks instead.
fn settle(pace: Pace) {
    // SAFETY: plain system calls on this process; a refusal changes nothing.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, if pace == Pace::Idle { 19 } else { 15 });
        // ioprio_set(IOPRIO_WHO_PROCESS, 0, IOPRIO_CLASS_IDLE).
        libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
        if pace == Pace::Idle {
            let param = libc::sched_param { sched_priority: 0 };
            libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn run(script: &str) -> (Job, mpsc::Receiver<String>, mpsc::Receiver<Outcome>) {
        let (ltx, lrx) = mpsc::channel();
        let (dtx, drx) = mpsc::channel();
        let job = Job::start(
            "/bin/sh".into(),
            vec!["-c".into(), script.into()],
            Pace::Idle,
            move |l| drop(ltx.send(l)),
            move |o| drop(dtx.send(o)),
        );
        (job, lrx, drx)
    }

    #[test]
    fn lines_come_and_the_end_says_why() {
        let (_job, lines, done) = run("echo one; echo two; echo oops >&2; exit 2");
        let end = done.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(end, Outcome::Exited { code: 2, said: "oops".into() });
        assert_eq!(lines.iter().collect::<Vec<_>>(), ["one", "two"]);
    }

    #[test]
    fn a_chatty_stderr_does_not_stall_it() {
        let (_job, lines, done) = run(
            "i=0; while [ $i -lt 9000 ]; do echo warning $i padding padding >&2; i=$((i+1)); done; echo end",
        );
        let end = done.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(matches!(end, Outcome::Exited { code: 0, .. }), "{end:?}");
        assert_eq!(lines.iter().collect::<Vec<_>>(), ["end"]);
    }

    #[test]
    fn cancel_ends_it_at_once() {
        let (job, lines, done) = run("echo up; exec sleep 60");
        lines.recv_timeout(Duration::from_secs(10)).unwrap();
        let t = Instant::now();
        job.cancel();
        assert_eq!(done.recv_timeout(Duration::from_secs(5)).unwrap(), Outcome::Cancelled);
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_missing_program_is_told() {
        let (tx, rx) = mpsc::channel();
        Job::start(
            "/nowhere/layover".into(),
            Vec::new(),
            Pace::Nice,
            |_| {},
            move |o| drop(tx.send(o)),
        );
        let end = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(end, Outcome::NotStarted(_)), "{end:?}");
    }

    #[test]
    fn it_runs_at_idle_priority() {
        // Fields 18 and 41 of stat: priority class shows as nice and policy
        // (5 is SCHED_IDLE).
        let (_job, lines, done) = run("cut -d' ' -f19,41 /proc/self/stat");
        let end = done.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(end, Outcome::Exited { code: 0, .. }));
        assert_eq!(lines.iter().collect::<Vec<_>>(), ["19 5"]);
    }
}
