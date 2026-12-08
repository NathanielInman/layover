<p align="center">
  <img src="docs/assets/mark.svg" width="46" alt="">
</p>

<h1 align="center">Layover</h1>

<p align="center">
  <img src="docs/assets/hero.svg" width="100%" alt="A floating waybar of frosted pills over a desktop with a terminal, where layover wear lists every hack passing rule one: Night Mail, Frost Aurora, Signal Lamps, Starfield, Menger Vault, Quasi Lattice, Ripple Tank, Moire Loom, Julia Filigree, Prism Barrel, Helix Tunnel, Pulsar Ridge, Truchet Weave, Voronoi Glass, Apollonian Lace, Marble Vein, Flux Grid, Lava Drift, Klein Fold, Reagent Bloom, Fault Strata, Ember Plume, Spore Cloud, Crystal Reef, Flame Veil, Star Shell, Tidal Spiral, Silk Flurry, Fluid Beads, Silver Shoal, Wisp Swarm, Ribbon Trace, Cycloid Rose, Hyper Cell, Phase Knot, Conduit Run, Valence Spin, Facet Bloom, Far Meridian, Hive Wire, Gear Train, Guard&#x27;s Lantern, the Departure Board, Cipher Rain, Dispatch Crawl, Word Drift and Turntable with their average level, longest lit dwell and hottest area. Layover&#x27;s lamp in the bar is a dim moon. A click on it springs the drawer out: the Now tab says Armed with the idle line drawn to scale, the saver at 15m and the lock and screens off at 1h, nothing holding it, holds of 30m to 4h, and the hacks up next with Start saver now and Skip; the Hacks tab is a gallery of pictures of each hack with its family, passes, a star and a switch for the rotation, under a search box, filter chips, Measure and Audition; the History tab shows today as a strip and what the line did and why. A click outside closes it. The desk goes quiet, the clock jumps from 14:28 to 14:43, and the saver fades in over the whole screen, bar included: a dim mail train with lit windows crosses dark hills while the moon climbs across a field of drifting stars and signal lamps scroll past. It hands off through black to Signal Lamps, soft red, green, amber and frost lamps drifting out of focus. The mouse moves and the saver is gone at once. In the terminal layover hold 1h turns the lamp red with 1h beside it, its tooltip says held by you for 1h more, and layover release turns it dim again.">
</p>

<p align="center">
  <b>A screensaver for Wayland that looks after your monitor.</b><br>
  GPU hacks on overlay layer surfaces, an idle line that runs saver, lock and dark,<br>
  and a lamp in your bar that says why the screen did what it did.
</p>

<p align="center">
  <a href="https://github.com/NathanielInman/layover/actions/workflows/ci.yml"><img src="https://github.com/NathanielInman/layover/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/NathanielInman/layover/releases/latest"><img src="https://img.shields.io/github/v/release/NathanielInman/layover?color=88c0d0&amp;label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/burn--in-tested%20in%20CI-88c0d0" alt="Burn-in tested in CI">
  <img src="https://img.shields.io/badge/Arch%20%2B%20Hyprland%20first-Linux%20%C2%B7%20Wayland-a3be8c" alt="Arch and Hyprland first; Linux with Wayland">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-b48ead" alt="MIT license"></a>
</p>

A layover is the rest a train crew takes between runs. Layover is what your
desk does between yours. [Switchyard](https://github.com/NathanielInman/switchyard)
dispatches your work, [Roundhouse](https://github.com/NathanielInman/roundhouse)
says whether the machine is fit to run it, and Layover looks after the screen
while you're away.

Layover is early. It runs on Hyprland. sway and niri have the protocols it
needs, and are untested beyond a headless sway. `docs/design.md` is the spec.

## Why

xscreensaver is an X11 program. Under Wayland it can't tell when you're idle
and can't lock, so most Wayland desks run hypridle, a shell script and a
lock screen, and the screen just goes black. Layover brings the hacks back,
draws them with the GPU across every output as one picture (a Samsung G9
split into two outputs gets one 32:9 scene), and treats your panel like an
OLED it has to look after.

## Rule one

Every hack wears the panel evenly, gently and briefly.

1. **Nothing holds still.** A lit pixel changes within 20 seconds, and the
   whole frame slowly orbits.
2. **Dim by default.** No subpixel above 60%, and a limiter holds the
   frame's average under 12%.
3. **Share the load across subpixels.** Colors turn through the color wheel
   every 6 minutes so red, green and blue age together, and white is capped.
4. **Take turns, then rest.** Hacks hand off every 10 minutes, and the run
   ends with the screens off.
5. **Measured, not eyeballed.** Every hack passes a wear test in CI: an
   hour rendered headless, light added up per pixel, checked against the
   budget.
6. **Safe defaults, honest warnings.** You can change any limit. The shipped
   config says why each exists, and `layover check` and the lamp list every
   value you've loosened.

## The idle line

| After | What happens |
| --- | --- |
| 15 minutes idle | A hack starts. Any key, click or real pointer movement dismisses it. |
| 1 hour idle | The session locks (hyprlock) and the screens turn off. |

While a lock screen is up and the screens are on, they turn off after a
minute: a lock screen doesn't move. Both timings go down to 1 minute or off.
The session also locks before the machine sleeps and when something runs
`loginctl lock-session`.

When something goes wrong, Layover tries again and says so. A saver that dies
is started again, a lock that doesn't come up is run again and never counts
as locked, and a monitor that wakes itself in the dark is turned off again.
While one of them keeps failing the moon turns amber or red (see [the lamp](#the-lamp)) and its tooltip says which.

Some things hold the line: a window keeping the screen on (a video), an app
recording from a microphone (a call), Logbook on air, a meeting about to
start on Timetable (the saver only), and `layover hold`. Playing audio holds
only the dark, so music never leaves a still desktop on the panel: the saver
runs instead. Audio never holds the lock, and never keeps a lock screen lit:
with the shipped settings a desk with music on locks after an hour and its
screens go off a minute later. Set `lock = "off"` or a later `dark` if you
listen for longer. Idle inhibitors from windows that hold one all the time
(T3 Code's) are ignored on Hyprland, which says which window holds one; on
other compositors every inhibitor holds the line.

## The line

Layover reads the other tools on the desk from the lamps they print for
waybar ([Timetable](https://github.com/NathanielInman/timetable),
[Switchyard](https://github.com/NathanielInman/switchyard), Waybill,
[Signal Box](https://github.com/NathanielInman/credential-broker),
[Roundhouse](https://github.com/NathanielInman/roundhouse),
[Tablet](https://github.com/NathanielInman/tablet),
[Logbook](https://github.com/NathanielInman/logbook),
[Tannoy](https://github.com/NathanielInman/tannoy)). Whichever are
installed:

- **Hold the saver.** Logbook on air holds everything; a meeting about to
  start holds the saver.
- **Cheap mode.** While Switchyard builds on its main line or Roundhouse
  warns about heat, the saver draws at half rate, half size and three
  quarters of the brightness, and says so on the lamp.
- **The Departure Board.** A hack you can read from across the room: a row
  per tool with its state ("MEETING IN 7M", "33 TASKS WAIT ON YOU", "AGENT
  ASKS FOR A KEY"). States and counts only: song titles, meeting names,
  secret names and task text never reach the screen.

`[feeds]` in the config names each tool's command, turns one off with `[]`,
and turns the holds and cheap mode off.

## Install

The [releases](https://github.com/NathanielInman/layover/releases) have
binaries for x86_64 and aarch64 Linux (glibc 2.39 or newer), with the unit and
the examples beside them:

```sh
mkdir -p /tmp/layover && cd /tmp/layover
curl -fLO https://github.com/NathanielInman/layover/releases/latest/download/layover-x86_64-unknown-linux-gnu.tar.gz
curl -fLO https://github.com/NathanielInman/layover/releases/latest/download/SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
tar -xzf layover-x86_64-unknown-linux-gnu.tar.gz
install -Dm755 layover layover-board -t ~/.local/bin/
```

Or build it, which needs Rust and git (for the commit `layover --version`
shows):

```sh
cargo build --release --locked
install -Dm755 target/release/layover target/release/layover-board -t ~/.local/bin/
```

It needs a Vulkan driver, `pactl` (for the audio and microphone holds),
GTK4 and `gtk4-layer-shell` (for the drawer) and a compositor with
`ext-idle-notify-v1`, `wlr-layer-shell` and `wlr-output-power-management`.

It locks with `hyprlock`, which needs its own config at
`~/.config/hypr/hyprlock.conf`: without one it exits and nothing locks.
Another locker goes in `lock_command`, for example `["swaylock"]`.

Start the daemon with your session, in place of hypridle. It covers
hypridle's idle timeouts, `lock-session` and locking before sleep. It doesn't
read D-Bus idle inhibits (`org.freedesktop.ScreenSaver`) or `systemd-inhibit
--what=idle`, so hold the line by hand for an app that uses only those. With
systemd, copy `packaging/systemd/layover.service` (`systemd/layover.service`
in a release) to `~/.config/systemd/user/`, set
`ExecStart=%h/.local/bin/layover daemon`, and run
`systemctl --user enable --now layover.service`. Or from Hyprland (0.55+,
Lua config):

```lua
hl.exec_cmd("~/.local/bin/layover daemon")
```

Then add the lamp to waybar from `packaging/examples/waybar-modules.jsonc`
and `packaging/examples/waybar-style.css`, and run `layover doctor`. It
checks the config, the daemon and `layover.service`, the three Wayland
protocols, the Vulkan adapter, `pactl`, Hyprland's socket, the lock command,
logind, the feeds, the waybar module and the drawer with its libraries, and
exits 1 when something is broken.

### Upgrading

Install as above, then restart what was running:

```sh
systemctl --user restart layover.service
pkill -x layover-board     # the drawer starts again when you open it
layover doctor             # says so when the daemon is another build
```

Until the restart, the old daemon keeps starting the saver it was built with.

## Locking, and a YubiKey on the lock screen

Layover runs your lock command (`hyprlock` by default) as the screens go off,
and never draws a password prompt itself. To unlock hyprlock with a touch of
a YubiKey instead of (or as well as) your password, use `pam_u2f`. A
suggestion, not tested on every setup:

```sh
sudo pacman -S pam-u2f
mkdir -p ~/.config/Yubico
pamu2fcfg > ~/.config/Yubico/u2f_keys      # touch the key when it blinks
```

Then add one line to `/etc/pam.d/hyprlock`, above `auth include login`:

```
auth sufficient pam_u2f.so cue
```

`sufficient` lets the key alone unlock; `required` asks for the key and your
password. Keep a root shell open while you try it, lock with your usual
bind, press Enter on the empty field and touch the key when the cue shows.

## The lamp

| Lamp | Means |
| --- | --- |
| dim moon | armed, waiting; in the last five minutes it counts down to the saver |
| amber moon | the saver won't come: something holds it (a meeting about to start), `line.saver` is off, or it keeps failing; or part of the config can't be used |
| red moon | the screens won't turn off: your own hold (it shows its minutes left), something holding the dark (a video, a call), `line.dark` off, or a screen that keeps waking; or the lock failed |
| frost moon | a hack is running |
| none | the daemon isn't running |

The tooltip says what and why. `[lamp]` in the config sets which of these is
amber, red or neither (`hold`, `saver`, `dark`, `lock`, `config` and
`loosened`, for every other value looser than shipped, which leaves the moon
dim by default):

```toml
[lamp]
hold = "warn"      # your own hold amber instead of red
loosened = "warn"  # any loosened value turns the moon amber
```

Click it and the drawer springs out of the moon; middle-click starts the
saver now, right-click opens a quick menu (holds of 30m to 4h, Start saver
now, Audition, Release), and the wheel lengthens or shortens a hold by 15
minutes. The tooltip leads with the state and why in bold.

## The drawer

Three tabs. **Now** shows the state and why, the idle line drawn to scale
with how long you've been away and how long until each station, what is
holding the line and what each hold stops, holds of 30m to 4h, the next few
hacks with Start saver now and Skip, and anything looser than shipped with
what it risks. **Hacks** is a gallery of every hack with its picture (hover
to play it), a switch to take it out of the rotation and a star to bring it
up twice a round; click one for its sheet with its loop, how it changes over
a few minutes, a 20 second Preview and its wear numbers against your budget.
**Audition** (on the Hacks tab, or `layover audition`) steps through every
hack on the screen itself: arrows step, `k` keeps one or leaves it out, `s`
stars it, Escape ends it. **History** shows today as a strip (armed, saver,
held, dark) and the last 50 things the line did, with the time and why; a
saver run shows the hacks it showed. Keys: Tab or `1` to `3` for the tabs,
`n` start, `h` hold, `+` and `-` lengthen or shorten a hold, `r` release,
`/` find a hack, and Escape steps back, then closes. It looks like every
other drawer of the suite; restyle them all in
`~/.config/bar-anchor/style.css`, or Layover's alone in
`~/.config/layover/style.css`. An edit shows at once.

## Commands

```
layover daemon                 run the idle line
layover bar                    the waybar module
layover toggle [--center]      open or close the drawer from the clicked moon
layover menu [--center]        the quick menu (the lamp's right click)
layover status                 what the idle line is doing, and why
layover now | stop             start or stop the saver
layover hold 1h | release      hold the line, or end the hold
layover hold +15m | -15m       lengthen or shorten your hold
layover next [<id>]            start the next run with a hack, or skip the one up next
layover check                  check the config and list loosened values
layover doctor                 check the setup (exits 1 when something is broken)
layover hacks                  list the hacks (* in the rotation, ** starred)
layover rotation <id> never|sometimes|often
                               take a hack out of the rotation, put it back, or star it
layover audition [--from <id>] step through every hack on the screen: arrows step,
                               k keeps or leaves one out, s stars it, Esc ends
layover saver --hack starfield --for 20s
                               show a hack now, without the daemon
layover wear [<id>...]         run the wear test against your config and write heat maps
layover thumbs [--force]       draw the drawer's thumbnails (the drawer runs it when they're stale)
```

## Hacks

| Hack | |
| --- | --- |
| `night-mail` | A mail train crosses dark hills while the moon climbs across the sky. |
| `frost-aurora` | Frost, green and purple curtains over black mountains. |
| `signal-lamps` | Out-of-focus yard lamps drifting in the dark, a few of them blinking. |
| `starfield` | The classic flight through the stars, rebuilt for 32:9. |
| `menger-vault` | An endless vaulted Menger sponge curving through the dark (after Menger by Jamie Zawinski). |
| `quasi-lattice` | Shifting aperiodic crystal tilings from interfering plane waves (after Quasicrystal by Jamie Zawinski). |
| `ripple-tank` | Rings from drifting sources cross into shifting interference bands (after Interference by Hannu Mallat). |
| `moire-loom` | Overlapping optical rulings weave shifting watered-silk interference bands (after Moire and Moire2 by Jamie Zawinski). |
| `julia-filigree` | Luminous Julia-set filaments morphing across the dark (after Julia by Sean McCullough). |
| `prism-barrel` | Stained-glass shards and sweeping arcs tumbling through shifting mirror chambers (after Kaleidescope by Ron Tapia). |
| `helix-tunnel` | Curving helical ribs, vortex bands and rushing starlight (after Atunnel by Roman Podobedov, Timetunnel by Sean Brennan and Wormhole by Jon Rafkind). |
| `pulsar-ridge` | Hidden-line pulsar ridgelines scrolling across the dark (after Unknown Pleasures by Jamie Zawinski). |
| `truchet-weave` | Multi-scale interlaced Truchet arcs and chevron ribbons weaving across the dark (after Truchet by Adrian Likins). |
| `voronoi-glass` | Drifting Voronoi cells with beveled crystal borders, faceted glass interiors and glowing nuclei (after Voronoi by Jamie Zawinski). |
| `apollonian-lace` | Nested tangent Apollonian circles and Mobius-drifting Descartes rings across the dark (after Apollonian by Allan R. Wilks and David Bagley). |
| `marble-vein` | Domain-warped marble veins and combed ebru ink ribbons folding across the dark (after Marbling by Jamie Zawinski and Dave Odell). |
| `flux-grid` | Undulating 3D wave-lattice canopy with wireframe ribs, faceted tiles and rolling sinusoidal swells across the dark (after Gflux by Josiah Pease and CWaves by Jamie Zawinski). |
| `lava-drift` | Buoyant 3D molten wax columns rising, merging into stretched necks and pinching apart across the dark (after Lavalite by Jamie Zawinski and Metaballs by W.P. van Paassen). |
| `klein-fold` | Sculptural 3D manifolds drifting and morphing across the dark between superquadrics, figure-8 Klein bottles and 4D hypertori (after Superquadrics by Ed Mackey, Klein and Hypertorus by Carsten Steger). |
| `reagent-bloom` | Reaction-diffusion waves, curling spirals and coral blooms drifting across the dark (after RD-Bomb by Scott Draves). |
| `fault-strata` | Growing crystalline cracks halting in T-junctions with one-sided watercolor sand strata drifting across the dark (after Substrate by Jared Tarbell and Mike Kershaw). |
| `ember-plume` | Buoyant curling flames, glowing ember beds and drifting cinders rising across the dark (after XFlame by Carsten Haitzler). |
| `spore-cloud` | Competing cellular-automaton colonies and age-limited Life clouds blooming, colliding and fading across the dark (after Cloudlife by Don Marti and Petri by Dan Bornstein). |
| `crystal-reef` | Branching coral dendrites and faceted frost crystals accreting and dissolving across the dark (after Coral by Frederick Roeber and Crystal by Jouk Jansen). |
| `flame-veil` | Luminous iterated-function fractal flames and drifting IFS attractors woven across the dark (after Flame by Scott Draves and Patrick Naughton, and IFS by Pascal Massimino). |
| `star-shell` | Aerial chrysanthemum, willow, ring and strobe firework shells climbing and bursting into drifting spark trails across the dark (after Fireworkx by Rony B. Chandran and Pyro by Jamie Zawinski). |
| `tidal-spiral` | Colliding 3D spiral galaxies pulling luminous tidal bridges and orbital star streams across the dark (after Galaxy by Uli Siegmund, Harald Backert and Hubert Feyrer, and Grav by Greg Bowering). |
| `silk-flurry` | Silky 3D plasma ribbons and luminous smoke tendrils streaming from orbiting sparks across the dark (after Flurry by Calum Robinson and Tobias Sargeant). |
| `fluid-beads` | Luminous fluid beads sloshing, colliding and cascading through tilting gravity chambers across the dark (after Fluidballs by Peter Birtles and Jamie Zawinski). |
| `silver-shoal` | Bioluminescent boid schools and darting swarms weaving, banking and scattering across the dark (after GLSchool by David C. Lambert and Swarm by Jeff Butterworth). |
| `wisp-swarm` | Translucent X-ray critter wakes and wind-casting scent seekers weaving glowing trails across the dark (after XRaySwarm by Chris Leger and Anemotaxis by Eugene Balkovsky). |
| `ribbon-trace` | Bouncing vector ribbons, hollow triads, twisted quads and gravity arcs fanning across the dark (after Qix by Jamie Zawinski). |
| `cycloid-rose` | Nested spirograph gears, Ptolemaic epicycle linkages and twin-pen guilloche rosettes drifting across the dark (after XSpirograph by Rohit Singh and Epicycle by James Youngman). |
| `hyper-cell` | Four-dimensional regular polytopes rotating and turning inside out across the dark (after Hypercube by Joe Keane and Jamie Zawinski, and Polytopes by Carsten Steger). |
| `phase-knot` | Phase-drifting Lissajous loops, beaded harmonic worms, 3D knots and twisted phase ribbons across the dark (after Lissie by Alexander Jolk and Lisa by Caleb Cullen). |
| `conduit-run` | Glossy pipes laying themselves through a 3D lattice on ball joints and rounded elbows, then draining away for the next run (after Pipes by Marcelo F. Vianna). |
| `valence-spin` | Ball-and-stick molecules tumbling across the dark, from benzene and caffeine to a buckyball and a salt crystal (after Molecule by Jamie Zawinski). |
| `facet-bloom` | The uniform polyhedra, Platonic, Archimedean, snub and stellated, tumbling across the dark and each growing out of the last (after Polyhedra by Zvi Har'El and Jamie Zawinski). |
| `far-meridian` | Procedural worlds turning through day and night as they drift across the dark: seas and cities, rust deserts, ice, ringed giants and lava (after GLPlanet by David Konerding). |
| `hive-wire` | Glowing wires crawl cell to cell across a slowly turning honeycomb, branching out from a few sparks and fading behind their own front (after Hextrail by Jamie Zawinski). |
| `gear-train` | Involute gears meshing in an open trio, a planetary set and a compound train, tumbling slowly as they drift across the dark (after Gears by Jamie Zawinski, after Brian Paul's glxgears). |
| `guards-lantern` | A guard's lantern searches a dark platform, and your pictures show only where its light falls (after Spotlight by Rick Schultz). Needs `[saver] images` or `[saver.immich]`. |
| `departure-board` | Split-flap rows from the other tools on the desk. Text-heavy, so it drifts, flaps and hands off after 3 minutes. |
| `cipher-rain` | Strands of signal marks raining down columns at five depths as the camera drifts between them (after GLMatrix and XMatrix by Jamie Zawinski). Text-heavy, so it hands off after 3 minutes. |
| `dispatch-crawl` | A dispatch from the night line crawling up a plane tipped back toward the stars and fading into the distance (after Starwars by Jamie Zawinski and Claudio Matsuoka). Text-heavy, so it hands off after 3 minutes. |
| `word-drift` | Short lines from the night line gliding in letter by letter, bobbing for a moment and peeling away to make room for the next (after Fontglide by Jamie Zawinski). Text-heavy, so it hands off after 3 minutes. |
| `turntable` | Station notices whose lines spin on their own axes one after another to turn the page (after FlipText by Jamie Zawinski). Text-heavy, so it hands off after 3 minutes. |

A hack is one WGSL function, `hack(p, t) -> color`, in
`crates/layover-hacks/src/hacks/`. The care pass applies rule one after it,
and the wear test decides whether it ships.

Picture hacks like Guard's Lantern draw from your own pictures and nothing else:
Layover never captures the desktop, which would show your open windows to anyone
walking past. Point `[saver] images` at a folder (subfolders are searched too),
or pull dynamically from Immich with `[saver.immich]`:

```toml
[saver]
images = "~/Pictures/layover"
```

```toml
[saver.immich]
url = "http://192.168.1.51:30041"
key_command = ["broker", "get", "IMMICH_API_KEY"]
people = ["Alice", "Bob"]
albums = ["Family"]
favorites = false
```

Without either source they sit out of the rotation.

## Config

`~/.config/layover/layover.toml`. Every key, with its reason and warning, is
in [`packaging/examples/config.toml`](packaging/examples/config.toml). A
missing file means the shipped defaults.

## License

MIT
