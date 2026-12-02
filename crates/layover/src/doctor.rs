//! `layover doctor`: gathers what the compositor, the GPU, pactl, Hyprland,
//! the daemon and waybar say, and prints one line per check. Everything here
//! reads; the only programs it runs are `pactl` and `systemctl --user
//! is-active`. The plain-data checks are in `layover_core::doctor`.

use anyhow::{Context, Result};
use layover_core::config::Config;
use layover_core::doctor::{self, Check};
use layover_core::feeds::Feed;
use layover_core::paths;
use std::path::Path;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

/// The path with the home folder written as `~`.
fn tilde(p: &Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    match p.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

struct Registry;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Registry {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Every global the compositor offers, as `(interface, version)`.
fn globals() -> Result<Vec<(String, u32)>> {
    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, _queue) =
        registry_queue_init::<Registry>(&conn).context("reading Wayland globals")?;
    Ok(globals.contents().clone_list().into_iter().map(|g| (g.interface, g.version)).collect())
}

fn config(checks: &mut Vec<Check>) -> Config {
    let path = paths::config_file();
    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            checks.push(Check::fail("config", format!("{}: {e:#}", tilde(&path))));
            return Config::load_or_salvage(&path).0;
        }
    };
    checks.push(if path.exists() {
        Check::ok("config", tilde(&path))
    } else {
        Check::info("config", "no config file, using the shipped defaults")
    });
    if let Err(e) = layover_hacks::run_order(&cfg.saver) {
        checks.push(Check::fail("hacks", format!("[saver] {e}")));
    }
    for u in layover_hacks::unknown_ids(&cfg.saver) {
        checks.push(Check::info("hacks", u));
    }
    checks.push(pictures(&cfg.saver));
    match cfg.loosened().len() {
        0 => {}
        n => checks.push(Check::info(
            "limits",
            format!(
                "{n} value{} looser than shipped (`layover check` lists them)",
                if n == 1 { " is" } else { "s are" }
            ),
        )),
    }
    cfg
}

/// The picture source (`[saver.immich]` or `[saver] images`): how many
/// pictures the picture hacks have, or why they sit out.
fn pictures(saver: &layover_core::config::Saver) -> Check {
    if let Some(host) = saver.immich.base_url() {
        return match layover_hacks::immich::inspect(&saver.immich) {
            Err(e) => Check::fail("pictures", format!("immich: {e:#}")),
            Ok(report) => {
                let mut unmatched = String::new();
                if !report.missing_people.is_empty() {
                    unmatched.push_str(&format!(
                        "; unmatched people: {}",
                        report.missing_people.join(", ")
                    ));
                }
                if !report.missing_albums.is_empty() {
                    unmatched.push_str(&format!(
                        "; unmatched albums: {}",
                        report.missing_albums.join(", ")
                    ));
                }
                if report.count == 0 {
                    Check::info(
                        "pictures",
                        format!(
                            "0 matching pictures from {host}: the picture hacks sit out{unmatched}"
                        ),
                    )
                } else {
                    Check::ok("pictures", format!("{} from {host}{unmatched}", report.count))
                }
            }
        };
    }
    let Some(dir) = saver.images_dir() else {
        return Check::info(
            "pictures",
            "no [saver] images folder or [saver.immich]: the picture hacks sit out",
        );
    };
    if !dir.is_dir() {
        return Check::fail("pictures", format!("[saver] images: {} is not a folder", tilde(&dir)));
    }
    match layover_hacks::pictures::scan(&dir).len() {
        0 => Check::info(
            "pictures",
            format!("no JPEG, PNG or WebP in {}: the picture hacks sit out", tilde(&dir)),
        ),
        n => Check::ok("pictures", format!("{n} in {}", tilde(&dir))),
    }
}

fn daemon() -> Vec<Check> {
    let mut out = vec![];
    let alive = crate::ask(&layover_core::protocol::Request::Status);
    out.push(match &alive {
        Ok(lamp) => Check::ok(
            "daemon",
            format!("running: {}", lamp.tooltip.lines().next().unwrap_or_default()),
        ),
        Err(_) => Check::fail(
            "daemon",
            "not running (`systemctl --user start layover.service`, or `layover daemon`)",
        ),
    });
    if alive.is_ok() {
        let running = crate::daemon_version();
        out.push(match running {
            Ok(v) if v == crate::VERSION => Check::ok("version", v),
            Ok(v) => Check::fail(
                "version",
                format!("the daemon is {v} and this is {}: restart the daemon", crate::VERSION),
            ),
            Err(_) => Check::fail(
                "version",
                format!("the daemon is an older build than {}: restart the daemon", crate::VERSION),
            ),
        });
    }
    let state = std::process::Command::new("systemctl")
        .args(["--user", "is-active", "layover.service"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    match state.as_deref() {
        Ok("active") => out.push(Check::ok("layover.service", "active")),
        Ok("failed") => out.push(Check::fail(
            "layover.service",
            format!("failed (see {})", tilde(&paths::log_file())),
        )),
        Ok(s) if alive.is_ok() => out.push(Check::info(
            "layover.service",
            format!("{s}; the daemon was started some other way"),
        )),
        Ok(s) => out.push(Check::info("layover.service", s.to_string())),
        Err(_) => {}
    }
    out
}

fn pactl() -> Check {
    match crate::daemon::command_output("pactl", &["-f", "json", "list", "sink-inputs"]) {
        Some(json) => match layover_core::holds::audio_playing(&json) {
            Ok(playing) => Check::ok(
                "pactl",
                format!(
                    "the audio and microphone holds read it (audio {})",
                    if playing { "playing" } else { "quiet" }
                ),
            ),
            Err(e) => Check::fail("pactl", format!("{e:#}")),
        },
        None if crate::feeds::resolve("pactl").is_some() => {
            Check::fail("pactl", "did not answer; the audio and microphone holds are off")
        }
        None => Check::fail("pactl", "not installed; the audio and microphone holds are off"),
    }
}

fn feeds(cfg: &Config) -> Check {
    let (mut reading, mut missing) = (vec![], vec![]);
    for feed in Feed::ALL {
        let Some(prog) = cfg.feeds.command(feed).first() else { continue };
        if crate::feeds::resolve(prog).is_some() {
            reading.push(feed.key());
        } else {
            missing.push(feed.key());
        }
    }
    let mut detail = if reading.is_empty() {
        "reading none".to_string()
    } else {
        format!("reading {}", reading.join(", "))
    };
    if !missing.is_empty() {
        detail.push_str(&format!(" (not installed: {})", missing.join(", ")));
    }
    Check::info("feeds", detail)
}

/// Everything `layover doctor` checks, in the order it prints them.
pub fn checks() -> Vec<Check> {
    let mut out = vec![];
    let cfg = config(&mut out);
    out.extend(daemon());
    match globals() {
        Ok(g) => out.extend(doctor::compositor(&g, &cfg, crate::looker::hyprland_here())),
        Err(e) => out.push(Check::fail("Wayland", format!("{e:#}"))),
    }
    out.push(match layover_hacks::gpu::Gpu::headless() {
        Ok(gpu) => Check::ok("Vulkan", gpu.describe()),
        Err(e) => Check::fail("Vulkan", format!("{e:#}")),
    });
    out.push(pactl());
    if cfg.holds.inhibitors {
        out.push(match crate::daemon::hyprland_request("j/clients") {
            Some(_) => Check::ok("Hyprland IPC", "idle inhibitors are read from its clients"),
            None if crate::looker::hyprland_here() => {
                Check::fail("Hyprland IPC", "its socket is there but doesn't answer")
            }
            None => Check::info("Hyprland IPC", "not Hyprland; the compositor counts inhibitors"),
        });
    }
    let prog = cfg.line.lock_command.first().map(String::as_str).unwrap_or("");
    out.push(doctor::lock(&cfg, crate::feeds::resolve(prog), doctor::hyprlock_config()));
    out.push(match crate::logind::check() {
        Ok(()) if !cfg.line.lock_before_sleep => {
            Check::info("logind", "answers; line.lock_before_sleep is off")
        }
        Ok(()) => Check::ok("logind", "locks before sleep and on `loginctl lock-session`"),
        Err(e) => {
            Check::info("logind", format!("no answer, so nothing locks before sleep ({e:#})"))
        }
    });
    for (key, cmd) in
        [("dark_command", &cfg.line.dark_command), ("wake_command", &cfg.line.wake_command)]
    {
        if let Some(prog) = cmd.first()
            && crate::feeds::resolve(prog).is_none()
        {
            out.push(Check::fail(key, format!("line.{key} runs `{prog}`, which is not installed")));
        }
    }
    out.push(feeds(&cfg));
    out.push(match layover_core::waybar::config_path() {
        Some(p) => {
            // The module may sit in a file the config includes.
            let has = p
                .parent()
                .and_then(|d| std::fs::read_dir(d).ok())
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().is_file())
                .map(|e| e.path())
                .chain([p.clone()])
                .filter_map(|f| std::fs::read_to_string(f).ok())
                .any(|text| doctor::module_in(&text));
            if has {
                Check::ok("waybar config", format!("{}: has `layover bar`", tilde(&p)))
            } else {
                Check::info(
                    "waybar config",
                    format!(
                        "no module next to {} runs `layover bar`, so there is no lamp",
                        tilde(&p)
                    ),
                )
            }
        }
        None => Check::info("waybar config", "not found"),
    });
    out.push(match bar_anchor::compositor() {
        Some(wm) => {
            Check::ok("compositor", format!("{wm}: the drawer opens from the clicked moon"))
        }
        None => Check::info("compositor", "not Hyprland, sway or niri; the drawer opens centered"),
    });
    let board = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("layover-board")))
        .filter(|p| p.exists());
    out.push(match board {
        Some(p) => Check::ok("drawer", tilde(&p)),
        None => Check::info("drawer", "layover-board is not next to layover; it must be on PATH"),
    });
    out.extend(doctor::libraries());
    out
}
