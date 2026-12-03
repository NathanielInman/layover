//! `layover`: the daemon, the saver, the waybar module and the CLI.

mod audition;
mod daemon;
mod doctor;
mod feeds;
mod hud;
mod locker;
mod log;
mod logind;
mod looker;
mod saver;
mod wayland;

use anyhow::{Context, Result, anyhow, bail};
use layover_core::config::{Concern, Config, Weight};
use layover_core::config_edit;
use layover_core::lamp::Lamp;
use layover_core::paths;
use layover_core::protocol::{Reply, Request};
use layover_core::span::parse_duration;
use layover_hacks::wear::{self, Budget};
use layover_hacks::{HACKS, renderer::CareSettings};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// The version and the commit it was built from.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), env!("LAYOVER_BUILD"));

const USAGE: &str = "\
layover: a screensaver for Wayland that looks after your monitor

Usage:
  layover daemon                 run the idle line (start it from your compositor)
  layover bar                    the waybar module: one JSON line per change
  layover toggle [--center]      open or close the drawer from the clicked moon
  layover show [--center]        open the drawer
  layover menu [--center]        the quick menu: holds, start, Audition (the lamp's right click)
  layover status                 what the idle line is doing, and why (exits 1 when the
                                 daemon isn't running)
  layover now                    start the saver now
  layover stop                   stop the saver
  layover hold <duration>        hold the saver, the lock and the dark (\"1h\", \"30m\");
                                 \"+15m\" or \"-15m\" lengthens or shortens a hold
  layover next [<id>]            start the next run with a hack, or skip the one up next
  layover release                end a hold
  layover check                  check the config and list every value looser than shipped
  layover doctor                 check the setup: the daemon, the compositor, Vulkan,
                                 pactl, the lock, waybar and the drawer
  layover hacks                  list the hacks (* in the rotation, ** starred)
  layover rotation <id> never|sometimes|often
                                 take a hack out of the rotation, put it back, or star it
  layover audition [--from <id>] step through every hack on the screen: arrows step,
                                 k keeps one in the rotation or leaves it out, s stars it,
                                 space pauses, Esc or a click ends it
  layover saver [--hack <id>]... [--for <duration>]
                                 show hacks now, without the daemon
  layover wear [<id>...] [--minutes <n>] [--out <dir>] [--canvas <W>x<H>]
                                 run the wear test against your config, on your desk or a
                                 canvas of that size, and write heat maps
  layover thumbs [<id>...] [--force] [--first=<id>,<id>] [--gentle]
                                 draw the drawer's thumbnails (only stale ones unless --force),
                                 some of them first, with a pause between
  layover --version

The config is ~/.config/layover/layover.toml; `layover check` explains it.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("layover: {e:#}");
            2
        }
    };
    std::process::exit(code);
}

fn load_config() -> Result<Config> {
    Config::load(&paths::config_file())
}

fn run(args: &[String]) -> Result<i32> {
    let Some(cmd) = args.first() else {
        print!("{USAGE}");
        return Ok(0);
    };
    let rest = &args[1..];
    // Before anything runs: asking what a command does must not do it.
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return Ok(0);
    }
    check_args(cmd, rest)?;
    match cmd.as_str() {
        "daemon" => daemon_cmd(),
        "saver" => saver_cmd(rest),
        "audition" => {
            let cfg = load_config()?;
            let from = match rest {
                [] => None,
                [flag, id] if flag == "--from" => Some(id.as_str()),
                _ => bail!("usage: layover audition [--from <id>]"),
            };
            let start = match from {
                Some(id) => HACKS
                    .iter()
                    .position(|h| h.id == id)
                    .ok_or_else(|| anyhow!("no hack called `{id}` (`layover hacks` lists them)"))?,
                None => 0,
            };
            let hacks = (0..HACKS.len()).map(|i| &HACKS[(start + i) % HACKS.len()]).collect();
            saver::run(&cfg, saver::Options { hacks, run_for: None, audition: true })?;
            Ok(0)
        }
        "bar" => bar(),
        "status" => {
            match ask(&Request::Status) {
                Ok(lamp) => println!("{}", lamp.tooltip),
                Err(_) if connect().is_err() => {
                    println!("{}", Lamp::off().tooltip);
                    println!(
                        "`layover doctor` says why; its log is {}.",
                        paths::log_file().display()
                    );
                    return Ok(1);
                }
                Err(e) => return Err(e.context("the daemon is running but didn't answer")),
            }
            Ok(0)
        }
        cmd @ ("toggle" | "show" | "menu") => {
            let cfg = load_config().unwrap_or_default();
            // Ask the compositor first: the cursor is still on the icon.
            let hint = layover_core::waybar::load_layout().unwrap_or_default().hint();
            let center = rest.iter().any(|a| a == "--center");
            let anchor = bar_anchor::anchor(&cfg.bar.namespace, hint, center);
            ask(&match cmd {
                "toggle" => Request::Toggle { anchor },
                "menu" => Request::Menu { anchor },
                _ => Request::Show { anchor },
            })?;
            Ok(0)
        }
        "now" => print_reply(ask(&Request::Now)?),
        "stop" => print_reply(ask(&Request::Stop)?),
        "release" => print_reply(ask(&Request::Release)?),
        "hold" => {
            let d = rest.first().ok_or_else(|| anyhow!("hold how long? e.g. `layover hold 1h`"))?;
            // `+15m` and `-15m` lengthen and shorten a hold (the lamp's wheel).
            let (sign, d) = match d.as_bytes().first() {
                Some(b'+') => (Some(1), &d[1..]),
                Some(b'-') => (Some(-1), &d[1..]),
                _ => (None, d.as_str()),
            };
            let secs = parse_duration(d).map_err(|e| anyhow!(e))?.as_secs();
            print_reply(ask(&match sign {
                Some(s) => Request::Extend { secs: s * secs as i64 },
                None => Request::Hold { secs },
            })?)
        }
        "next" => {
            let hack = rest.first().cloned();
            if let Some(id) = &hack
                && layover_hacks::find(id).is_none()
            {
                bail!("no hack called `{id}` (`layover hacks` lists them)");
            }
            ask(&Request::Next { hack: hack.clone() })?;
            match hack {
                Some(id) => println!("the next run starts with {id}"),
                None => println!("skipped the hack that was next"),
            }
            Ok(0)
        }
        "check" => check(),
        "doctor" => {
            let checks = doctor::checks();
            for c in &checks {
                println!("{}", c.line());
            }
            Ok(if layover_core::doctor::failed(&checks) { 1 } else { 0 })
        }
        "hacks" => {
            let cfg = load_config().unwrap_or_default();
            for h in HACKS {
                let mark = match cfg.saver.weight(h.id) {
                    Weight::Never => " ",
                    Weight::Sometimes => "*",
                    Weight::Often => "**",
                };
                println!("{mark:<2} {:<16} {}", h.id, h.about);
            }
            Ok(0)
        }
        "rotation" => rotation_cmd(rest),
        "wear" => wear_cmd(rest),
        "thumbs" => thumbs_cmd(rest),
        "-V" | "--version" | "version" => {
            println!("layover {VERSION}");
            Ok(0)
        }
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => bail!("no command `{other}` (`layover help` lists them)"),
    }
}

/// Refuse arguments a command doesn't take, so a typo is not ignored.
fn check_args(cmd: &str, rest: &[String]) -> Result<()> {
    let (most, flags): (usize, &[&str]) = match cmd {
        "daemon" | "bar" | "status" | "now" | "stop" | "release" | "check" | "doctor" | "hacks" => {
            (0, &[])
        }
        "toggle" | "show" | "menu" => (1, &["--center"]),
        "hold" | "next" => (1, &[]),
        _ => return Ok(()),
    };
    if let Some(odd) = rest
        .iter()
        .find(|a| rest.len() > most || (!flags.is_empty() && !flags.contains(&a.as_str())))
    {
        bail!("`layover {cmd}` doesn't take `{odd}` (`layover help` lists the commands)");
    }
    Ok(())
}

/// The daemon, on as much of the config as can be used: a typo must not cost
/// the saver, the lock and the dark.
fn daemon_cmd() -> Result<i32> {
    let (mut cfg, mut problems) = Config::load_or_salvage(&paths::config_file());
    if let Err(e) = layover_hacks::run_order(&cfg.saver) {
        problems.push(format!("[saver] {e}"));
        cfg.saver = Default::default();
    }
    daemon::run(cfg, problems).inspect_err(|e| log::log(&format!("the daemon ended: {e:#}")))?;
    Ok(0)
}

fn print_reply(lamp: Lamp) -> Result<i32> {
    println!("{}", lamp.tooltip);
    Ok(0)
}

fn connect() -> Result<UnixStream> {
    UnixStream::connect(paths::socket())
        .context("Layover's daemon isn't running (`layover daemon` starts it)")
}

fn ask(req: &Request) -> Result<Lamp> {
    let mut s = connect()?;
    s.set_read_timeout(Some(Duration::from_secs(11)))?;
    writeln!(s, "{}", serde_json::to_string(req)?)?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line)?;
    match serde_json::from_str::<Reply>(&line).context("the daemon's answer isn't a reply")? {
        Reply::Lamp(l) => Ok(l),
        Reply::Error { error } => bail!(error),
        Reply::Version { .. } => bail!("the daemon answered with its version"),
    }
}

/// The running daemon's version, for `layover doctor`.
fn daemon_version() -> Result<String> {
    let mut s = connect()?;
    s.set_read_timeout(Some(Duration::from_secs(11)))?;
    writeln!(s, "{}", serde_json::to_string(&Request::Version)?)?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line)?;
    match serde_json::from_str::<Reply>(&line)? {
        Reply::Version { version } => Ok(version),
        _ => bail!("an older build"),
    }
}

/// The waybar module: print the lamp on every change, and the off lamp
/// (then try again) whenever the daemon is gone.
fn bar() -> Result<i32> {
    let mut out = std::io::stdout().lock();
    let mut shown_off = false;
    loop {
        if let Ok(mut s) = connect()
            && writeln!(s, "{}", serde_json::to_string(&Request::Watch)?).is_ok()
        {
            shown_off = false;
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { break };
                let line = match serde_json::from_str::<Lamp>(&line) {
                    Ok(lamp) => markup(lamp).to_line(),
                    Err(_) => line,
                };
                writeln!(out, "{line}")?;
                out.flush()?;
            }
        }
        if !shown_off {
            writeln!(out, "{}", Lamp::off().to_line())?;
            out.flush()?;
            shown_off = true;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Waybar shows a custom module's tooltip as Pango markup: escape it, and
/// set the first line (the state and why) in bold.
fn markup(mut lamp: Lamp) -> Lamp {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut lines = lamp.tooltip.lines();
    let first = lines.next().map(|l| format!("<b>{}</b>", esc(l))).unwrap_or_default();
    let rest: Vec<String> = lines.map(esc).collect();
    lamp.tooltip = std::iter::once(first).chain(rest).collect::<Vec<_>>().join("\n");
    lamp
}

fn check() -> Result<i32> {
    let path = paths::config_file();
    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            println!("{}: {e:#}", path.display());
            let (cfg, problems) = Config::load_or_salvage(&path);
            println!("\nNot used, until you fix it:");
            for p in problems {
                println!("  {p}");
            }
            println!("The daemon runs on the rest: {}", cfg.summary());
            return Ok(1);
        }
    };
    println!(
        "{}",
        if path.exists() {
            path.display().to_string()
        } else {
            format!("{} (not found: shipped defaults)", path.display())
        }
    );
    println!("{}", cfg.summary());
    if let Err(e) = layover_hacks::run_order(&cfg.saver) {
        println!("[saver] {e}");
        return Ok(1);
    }
    for n in cfg.notes().into_iter().chain(layover_hacks::unknown_ids(&cfg.saver)) {
        println!("note: {n}");
    }
    let loose = cfg.loosened();
    if loose.is_empty() {
        println!("Every limit is at or inside the shipped value.");
        return Ok(0);
    }
    for (concern, title) in
        [(Concern::Panel, "puts your monitor at risk"), (Concern::Power, "costs power")]
    {
        let group: Vec<_> = loose.iter().filter(|l| l.concern == concern).collect();
        if group.is_empty() {
            continue;
        }
        println!("\nLooser than shipped, {title}:");
        for l in group {
            println!("  {} = {} (shipped {})\n    {}", l.key, l.value, l.shipped, l.why);
        }
    }
    Ok(0)
}

/// `layover rotation <id> <weight>`: through the daemon, so its rotation
/// changes at once; straight into the config when no daemon runs.
fn rotation_cmd(rest: &[String]) -> Result<i32> {
    let [id, weight] = rest else {
        bail!("usage: layover rotation <id> never|sometimes|often");
    };
    let weight: Weight = weight.parse().map_err(|e: String| anyhow!(e))?;
    if layover_hacks::find(id).is_none() {
        bail!("no hack called `{id}` (`layover hacks` lists them)");
    }
    let req = Request::Rotation { hack: id.clone(), weight };
    if connect().is_ok() {
        ask(&req)?;
    } else {
        let path = paths::config_file();
        let (text, cfg) = config_edit::plan_weight(&path, id, weight)?;
        layover_hacks::run_order(&cfg.saver).map_err(|e| anyhow!(e))?;
        config_edit::write(&path, &text)?;
    }
    println!(
        "{id}: {}",
        match weight {
            Weight::Never => "out of the rotation",
            Weight::Sometimes => "in the rotation",
            Weight::Often => "starred, twice a round",
        }
    );
    Ok(0)
}

fn saver_cmd(rest: &[String]) -> Result<i32> {
    // A config broken while the daemon runs must not cost the saver.
    let (cfg, problems) = Config::load_or_salvage(&paths::config_file());
    for p in problems {
        eprintln!("layover saver: config: {p}; that setting is not used");
    }
    let mut ids = Vec::new();
    let mut run_for = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--hack" => ids.push(it.next().ok_or_else(|| anyhow!("--hack needs an id"))?.clone()),
            "--for" => {
                let d = it.next().ok_or_else(|| anyhow!("--for needs a duration"))?;
                run_for = Some(parse_duration(d).map_err(|e| anyhow!(e))?);
            }
            other => bail!("unknown option `{other}`"),
        }
    }
    let hacks = if ids.is_empty() {
        layover_hacks::run_order(&cfg.saver)
            .or_else(|_| layover_hacks::run_order(&Default::default()))
    } else {
        layover_hacks::rotation(&ids)
    }
    .map_err(|e| anyhow!(e))?;
    saver::run(&cfg, saver::Options { hacks, run_for, audition: false })?;
    Ok(0)
}

/// Thumbnails this wide, in pixels.
const THUMB_WIDTH: u32 = 384;

/// `layover thumbs`: draws each hack's pictures for the drawer into the
/// cache, skipping ones already drawn from the same shader and canvas. The
/// drawer adds `--first=<id>,<id>` (what it needs soonest) and `--gentle` (a
/// pause after each hack, so the GPU has room for everything else).
fn thumbs_cmd(rest: &[String]) -> Result<i32> {
    use layover_core::thumbs::{Shot, ThumbIndex, canvas_from_hyprland, size_for};
    use layover_hacks::thumbs;
    let cfg = load_config()?;
    let force = rest.iter().any(|a| a == "--force");
    let ids: Vec<String> = rest.iter().filter(|a| !a.starts_with("--")).cloned().collect();
    let gentle = rest.iter().any(|a| a == "--gentle");
    let mut hacks = layover_hacks::rotation(&ids).map_err(|e| anyhow!(e))?;
    let first: Vec<&str> = rest
        .iter()
        .filter_map(|a| a.strip_prefix("--first="))
        .flat_map(|list| list.split(','))
        .collect();
    // Stable: the rest keep their order.
    hacks.sort_by_key(|h| first.iter().position(|id| *id == h.id).unwrap_or(first.len()));
    let canvas = daemon::hyprland_request("j/monitors")
        .and_then(|j| canvas_from_hyprland(&j))
        .unwrap_or([2560.0, 1440.0]);
    let size = size_for(canvas, THUMB_WIDTH);
    let dir = paths::thumbs_dir();
    let mut index = ThumbIndex::load(&dir).unwrap_or_default();
    // Another canvas makes every key stale, but the pictures stay until each
    // is drawn again: the drawer shows the old ones meanwhile.
    index.canvas = canvas;
    index.size = size;
    index.hacks.retain(|id, _| layover_hacks::find(id).is_some());
    index.loop_frames = thumbs::LOOP_FRAMES;
    index.loop_fps = thumbs::LOOP_FPS;
    let todo: Vec<_> = hacks
        .into_iter()
        .filter(|h| force || !index.fresh(&dir, h.id, &thumbs::key(h, canvas, size)))
        .collect();
    if todo.is_empty() {
        println!("every thumbnail is up to date ({})", dir.display());
        return Ok(0);
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let gpu = layover_hacks::gpu::Gpu::headless()?;
    let care = CareSettings::from_config(&cfg.care);
    for (i, hack) in todo.into_iter().enumerate() {
        if gentle && i > 0 {
            std::thread::sleep(Duration::from_millis(400));
        }
        let t = thumbs::render(&gpu, hack, &care, size, canvas)
            .with_context(|| format!("drawing {}", hack.id))?;
        for (shot, data) in
            [(Shot::Early, &t.early), (Shot::Still, &t.still), (Shot::Loop, &t.strip)]
        {
            thumbs::write_png(&ThumbIndex::file(&dir, hack.id, shot), data, size[0])?;
        }
        index.hacks.insert(hack.id.into(), thumbs::key(hack, canvas, size));
        // Saved after each hack, so the drawer fills in as they come.
        index.save(&dir)?;
        println!("{}", hack.id);
    }
    Ok(0)
}

fn wear_cmd(rest: &[String]) -> Result<i32> {
    let cfg = load_config()?;
    let args = WearArgs::parse(rest)?;
    let out = args.out.unwrap_or_else(|| paths::state_dir().join("wear"));
    let hacks = layover_hacks::rotation(&args.ids).map_err(|e| anyhow!(e))?;
    let desk = args
        .desk
        .or_else(|| daemon::hyprland_request("j/monitors").and_then(|j| desk_from_hyprland(&j)))
        .unwrap_or_else(wear::Desk::g9);
    std::fs::create_dir_all(&out).with_context(|| format!("creating {}", out.display()))?;
    let gpu = layover_hacks::gpu::Gpu::headless()?;
    let care = CareSettings::from_config(&cfg.care);
    let budget = Budget::from_care(&cfg.care);
    let runs = wear::desk_runs(&desk, args.minutes, cfg.power.render_scale);
    let mut failed = 0;
    let mut cache =
        layover_core::wear_cache::WearCache::load(&paths::wear_cache()).unwrap_or_default();
    for hack in hacks {
        let mut reports = Vec::new();
        for r in &runs {
            let report = wear::run(&gpu, hack, &care, &budget, r)?;
            println!("{}", report.summary());
            reports.push(report);
        }
        // The long run comes first: light adding up is what it measures.
        let long = &reports[0];
        let png = out.join(format!("{}.png", hack.id));
        long.write_heat_png(&png, 1024)?;
        let mut f: Vec<String> = Vec::new();
        for line in reports.iter().flat_map(|r| r.failures(&budget)) {
            if !f.contains(&line) {
                f.push(line);
            }
        }
        cache.set(layover_core::wear_cache::WearRow {
            id: hack.id.into(),
            key: wear::key(hack, &cfg.care),
            minutes: args.minutes,
            measured_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default(),
            average: reports.iter().map(|r| r.average).fold(0.0, f32::max),
            max_dwell_secs: reports.iter().map(|r| r.max_dwell_secs).max().unwrap_or(0),
            hot_spot: long.hot_spot,
            share: long.share,
            peak: reports.iter().map(|r| r.peak).fold(0.0, f32::max),
            failures: f.clone(),
        });
        // After each hack, so stopping early keeps what was measured.
        cache.save(&paths::wear_cache())?;
        if f.is_empty() {
            println!("  passes · heat map {}", png.display());
        } else {
            failed += 1;
            for line in f {
                println!("  FAILS: {line}");
            }
            println!("  heat map {}", png.display());
        }
    }
    Ok(if failed > 0 { 1 } else { 0 })
}

/// `layover wear`'s arguments.
#[derive(Debug)]
struct WearArgs {
    ids: Vec<String>,
    minutes: u32,
    out: Option<PathBuf>,
    /// The desk to measure instead of this one's.
    desk: Option<wear::Desk>,
}

impl WearArgs {
    fn parse(rest: &[String]) -> Result<WearArgs> {
        let mut args = WearArgs { ids: Vec::new(), minutes: 60, out: None, desk: None };
        let mut it = rest.iter();
        while let Some(a) = it.next() {
            let mut value = |what| it.next().ok_or_else(|| anyhow!("{a} needs {what}"));
            match a.as_str() {
                "--minutes" => {
                    args.minutes = value("a number")?
                        .parse()
                        .ok()
                        .filter(|m| (1..=24 * 60).contains(m))
                        .ok_or_else(|| anyhow!("--minutes needs 1 to 1440"))?;
                }
                "--out" => args.out = Some(PathBuf::from(value("a directory")?)),
                "--canvas" => {
                    let v = value("a size, like 2560x1440")?;
                    let side = |s: &str| s.parse::<u32>().ok().filter(|p| (64..=32768).contains(p));
                    let (w, h) = v
                        .split_once('x')
                        .and_then(|(w, h)| Some((side(w)?, side(h)?)))
                        .ok_or_else(|| anyhow!("--canvas {v}: expected a size, like 2560x1440"))?;
                    args.desk = Some(wear::Desk::single(w as f32, h as f32));
                }
                id if id.starts_with('-') => bail!("layover wear has no {id}"),
                id => args.ids.push(id.to_string()),
            }
        }
        Ok(args)
    }
}

/// The desk as Hyprland's `j/monitors` describes it: every monitor where it
/// sits on the canvas, in logical pixels.
fn desk_from_hyprland(json: &str) -> Option<wear::Desk> {
    let canvas = layover_core::thumbs::canvas_from_hyprland(json)?;
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    // One monitor's canvas is the monitor itself, turned and scaled; asking
    // for each alone keeps one reading of Hyprland's monitors.
    let mut rects = Vec::new();
    for m in v.as_array()? {
        let [w, h] = layover_core::thumbs::canvas_from_hyprland(&format!("[{m}]"))?;
        let at = |k: &str| m.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        rects.push([at("x"), at("y"), w, h]);
    }
    let left = rects.iter().map(|r| r[0]).fold(f32::INFINITY, f32::min);
    let top = rects.iter().map(|r| r[1]).fold(f32::INFINITY, f32::min);
    for r in &mut rects {
        (r[0], r[1]) = (r[0] - left, r[1] - top);
    }
    Some(wear::Desk { name: "desk".into(), canvas, outputs: rects })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_refuses_what_it_does_not_take() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(check_args("now", &args(&[])).is_ok());
        assert!(check_args("now", &args(&["please"])).is_err());
        assert!(check_args("toggle", &args(&["--center"])).is_ok());
        assert!(check_args("toggle", &args(&["--centre"])).is_err());
        assert!(check_args("hold", &args(&["-15m"])).is_ok());
        assert!(check_args("hold", &args(&["1h", "2h"])).is_err());
        assert!(check_args("wear", &args(&["starfield", "--minutes", "1"])).is_ok());
    }

    #[test]
    fn the_tooltip_is_escaped_markup_with_the_state_in_bold() {
        let lamp = Lamp::new("held", "Held by you for 1h more.\nmpv & <friends> keep it on".into());
        let t = markup(lamp).tooltip;
        assert_eq!(t, "<b>Held by you for 1h more.</b>\nmpv &amp; &lt;friends&gt; keep it on");
    }

    #[test]
    fn wear_takes_minutes_a_canvas_and_hacks_and_nothing_else() {
        let parse =
            |a: &[&str]| WearArgs::parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let a = parse(&["starfield", "--minutes", "5", "--canvas", "1440x2560"]).unwrap();
        assert_eq!((a.ids.as_slice(), a.minutes), (["starfield".to_string()].as_slice(), 5));
        assert_eq!(a.desk.unwrap().outputs, [[0.0, 0.0, 1440.0, 2560.0]]);
        let a = parse(&[]).unwrap();
        assert!(a.ids.is_empty() && a.minutes == 60 && a.desk.is_none());
        for bad in [
            ["--minutes", "0"],
            ["--minutes", "soon"],
            ["--canvas", "0x0"],
            ["--canvas", "2560"],
            ["--fast", "1"],
        ] {
            assert!(parse(&bad).is_err(), "{bad:?}");
        }
        assert!(parse(&["--minutes"]).is_err());
    }

    #[test]
    fn the_desk_is_every_monitor_where_it_sits() {
        let json = r#"[{"x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0},
                       {"x":-1080,"y":0,"width":3840,"height":2160,"scale":2.0,"transform":1}]"#;
        let d = desk_from_hyprland(json).unwrap();
        assert_eq!(d.canvas, [3640.0, 1920.0]);
        assert_eq!(d.outputs, [[1080.0, 0.0, 2560.0, 1440.0], [0.0, 0.0, 1080.0, 1920.0]]);
        assert_eq!(desk_from_hyprland("[]"), None);
    }
}
