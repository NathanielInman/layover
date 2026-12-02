//! The daemon's Wayland connection: idle notifications for each station and
//! output power for the dark. It runs on its own thread and reports to the
//! daemon's channel; output power is switched from the daemon's thread.

use crate::daemon::Msg;
use anyhow::{Context, Result, anyhow};
use layover_core::config::{Config, LockAt};
use layover_core::span::Span;
use layover_core::state::Station;
use std::collections::BTreeMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry, wl_seat},
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1, ext_idle_notifier_v1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1, zwlr_output_power_v1,
};

/// How long without input arms the first wake, in milliseconds.
const WAKE_MS: u32 = 100;

/// The idle probe's timeout: the desk has been idle this long when it fires.
pub const PROBE_SECS: u64 = 10;

/// The idle probe's notification.
pub struct Probe;

/// For a daemon that starts in the dark: the first input, however soon. The
/// other notifications only resume once they have fired, and none has yet.
pub struct Wake;

pub struct WlState {
    tx: Sender<Msg>,
    outputs: Outputs,
    /// Each output's power as the compositor last said, by global name.
    power: BTreeMap<u32, bool>,
}

/// The outputs by global name.
type Outputs = Arc<Mutex<BTreeMap<u32, wl_output::WlOutput>>>;

/// Which idle the stations count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idle {
    /// Input alone; Layover reads inhibitors itself.
    Input,
    /// Input and inhibitors: the protocol has nothing else.
    OldProtocol,
    /// Input and inhibitors: nothing else can read the inhibitors.
    NoHyprland,
}

/// Which idle to count under an idle protocol of `version`.
pub fn idle_kind(version: u32, inhibitors: bool, hyprland: bool) -> Idle {
    if version < 2 {
        Idle::OldProtocol
    } else if inhibitors && !hyprland {
        Idle::NoHyprland
    } else {
        Idle::Input
    }
}

/// What the compositor offers, for the log.
pub struct Offer {
    pub idle: Idle,
    pub output_power: bool,
    /// Every output is off already.
    pub all_off: bool,
}

/// Switches every output's power.
pub struct Screens {
    conn: Connection,
    qh: QueueHandle<WlState>,
    manager: Option<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1>,
    outputs: Outputs,
    controls: Vec<zwlr_output_power_v1::ZwlrOutputPowerV1>,
}

impl Screens {
    /// Turn every output off or on. False when the compositor has no output
    /// power management.
    pub fn set(&mut self, on: bool) -> bool {
        let Some(manager) = &self.manager else { return false };
        let mode =
            if on { zwlr_output_power_v1::Mode::On } else { zwlr_output_power_v1::Mode::Off };
        // Old controls first: one control per output at a time.
        for c in self.controls.drain(..) {
            c.destroy();
        }
        for (name, output) in self.outputs.lock().expect("outputs lock").iter() {
            if !output.is_alive() {
                continue;
            }
            let control = manager.get_output_power(output, &self.qh, *name);
            control.set_mode(mode);
            self.controls.push(control);
        }
        let _ = self.conn.flush();
        true
    }
}

pub fn start(cfg: &Config, tx: Sender<Msg>) -> Result<(Screens, Offer)> {
    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<WlState>(&conn).context("reading Wayland globals")?;
    let qh = queue.handle();
    let outputs = Outputs::default();
    let mut state = WlState { tx: tx.clone(), outputs: outputs.clone(), power: BTreeMap::new() };

    let seat: wl_seat::WlSeat =
        globals.bind(&qh, 1..=9, ()).context("the compositor has no seat")?;
    let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 =
        globals.bind(&qh, 1..=2, ()).map_err(|_| {
            anyhow!(
                "the compositor has no ext-idle-notify-v1, so Layover can't tell when you're idle"
            )
        })?;
    let manager: Option<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1> =
        globals.bind(&qh, 1..=1, ()).ok();
    for g in globals.contents().clone_list() {
        if g.interface == wl_output::WlOutput::interface().name {
            let o: wl_output::WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, ());
            outputs.lock().expect("outputs lock").insert(g.name, o);
        }
    }
    let all_off = all_off(&mut queue, &mut state, manager.as_ref());

    let idle = idle_kind(notifier.version(), cfg.holds.inhibitors, crate::looker::hyprland_here());
    let input_idle = idle == Idle::Input;
    let ms = |d: std::time::Duration| d.as_millis().min(u32::MAX as u128) as u32;
    let mut stations = Vec::new();
    if let Span::After(d) = cfg.line.saver {
        stations.push((Station::Saver, ms(d)));
    }
    if let LockAt::After(d) = cfg.line.lock {
        stations.push((Station::Lock, ms(d)));
    }
    if let Span::After(d) = cfg.line.dark {
        stations.push((Station::Dark, ms(d)));
    }
    if let Span::After(d) = cfg.line.locked_dark {
        stations.push((Station::LockedDark, ms(d)));
    }
    for (station, timeout) in stations {
        if input_idle {
            notifier.get_input_idle_notification(timeout, &seat, &qh, station);
        } else {
            notifier.get_idle_notification(timeout, &seat, &qh, station);
        }
    }
    // A short probe tells when the last input was, for the countdowns.
    let probe = ms(std::time::Duration::from_secs(PROBE_SECS));
    if input_idle {
        notifier.get_input_idle_notification(probe, &seat, &qh, Probe);
    } else {
        notifier.get_idle_notification(probe, &seat, &qh, Probe);
    }
    if all_off {
        if input_idle {
            notifier.get_input_idle_notification(WAKE_MS, &seat, &qh, Wake);
        } else {
            notifier.get_idle_notification(WAKE_MS, &seat, &qh, Wake);
        }
    }
    conn.flush().context("talking to the compositor")?;

    std::thread::Builder::new()
        .name("wayland".into())
        .spawn(move || {
            loop {
                if let Err(e) = queue.blocking_dispatch(&mut state) {
                    let _ = state.tx.send(Msg::WaylandGone(e.to_string()));
                    break;
                }
            }
        })
        .context("starting the Wayland thread")?;

    let offer = Offer { idle, output_power: manager.is_some(), all_off };
    Ok((Screens { conn, qh, manager, outputs, controls: Vec::new() }, offer))
}

/// Whether every output is off: the daemon may have been restarted in the
/// dark, and input must still wake the screens.
fn all_off(
    queue: &mut EventQueue<WlState>,
    state: &mut WlState,
    manager: Option<&zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1>,
) -> bool {
    let Some(manager) = manager else { return false };
    let qh = queue.handle();
    let controls: Vec<_> = state
        .outputs
        .lock()
        .expect("outputs lock")
        .iter()
        .map(|(name, o)| manager.get_output_power(o, &qh, *name))
        .collect();
    // The compositor says each output's power as its control is made.
    let told = queue.roundtrip(state).is_ok();
    for c in controls {
        c.destroy();
    }
    told && !state.power.is_empty() && state.power.values().all(|on| !on)
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for WlState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version }
                if interface == wl_output::WlOutput::interface().name =>
            {
                let o: wl_output::WlOutput = registry.bind(name, version.min(4), qh, ());
                state.outputs.lock().expect("outputs lock").insert(name, o);
                let _ = state.tx.send(Msg::OutputAdded);
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.power.remove(&name);
                if let Some(o) = state.outputs.lock().expect("outputs lock").remove(&name)
                    && o.version() >= 3
                {
                    o.release();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Station> for WlState {
    fn event(
        state: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        station: &Station,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let msg = match event {
            ext_idle_notification_v1::Event::Idled => Msg::Idled(*station),
            ext_idle_notification_v1::Event::Resumed => Msg::Resumed,
            _ => return,
        };
        let _ = state.tx.send(msg);
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Probe> for WlState {
    fn event(
        state: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &Probe,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The probe is the only notification that resumes after a short
        // idle: the stations only resume after they fired.
        let msg = match event {
            ext_idle_notification_v1::Event::Idled => Msg::IdleProbe,
            ext_idle_notification_v1::Event::Resumed => Msg::Resumed,
            _ => return,
        };
        let _ = state.tx.send(msg);
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Wake> for WlState {
    fn event(
        state: &mut Self,
        notification: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &Wake,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_idle_notification_v1::Event::Resumed = event {
            notification.destroy();
            let _ = state.tx.send(Msg::Resumed);
        }
    }
}

impl Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, u32> for WlState {
    fn event(
        state: &mut Self,
        _: &zwlr_output_power_v1::ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        output: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_power_v1::Event::Mode { mode: WEnum::Value(mode) } => {
                state.power.insert(*output, mode == zwlr_output_power_v1::Mode::On);
            }
            // An output that is gone fails too; only one still here matters.
            zwlr_output_power_v1::Event::Failed
                if state.outputs.lock().expect("outputs lock").contains_key(output) =>
            {
                let _ = state.tx.send(Msg::PowerFailed);
            }
            _ => {}
        }
    }
}

macro_rules! ignore_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for WlState {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore_events!(
    wl_seat::WlSeat,
    wl_output::WlOutput,
    ext_idle_notifier_v1::ExtIdleNotifierV1,
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inhibitors_are_never_lost_where_nothing_can_read_them() {
        assert_eq!(idle_kind(2, true, true), Idle::Input);
        assert_eq!(idle_kind(2, true, false), Idle::NoHyprland);
        assert_eq!(idle_kind(2, false, false), Idle::Input, "you turned them off");
        assert_eq!(idle_kind(1, true, true), Idle::OldProtocol);
    }
}
