# The xscreensaver catalog, and what Layover takes from it

xscreensaver ships about 250 hacks. This page sorts them by what Layover's
renderer would need to draw them, and by how well each fits rule one. It is
the source for the `layover` tasks in Waybill (`ref:hacks-catalog`).

Layover reimplements ideas, never code: each hack is written fresh in WGSL,
gets its own name, and credits the xscreensaver hack and author it follows in
its header comment and in `layover hacks`. Every one passes `layover wear`
before it joins the rotation.

## What the renderer can do today

Every Layover hack is one WGSL fragment shader (`crates/layover-hacks/src/hacks/`)
on top of `prelude.wgsl`. It gets time, canvas size and the board's storage
buffer, draws one pixel at a time, and keeps no memory between frames unless it
opts into Tier S (`feedback: Some(...)`), which steps ping-pong `Rgba16Float`
state textures with a per-hack fade before drawing, Tier P
(`particles: Some(...)`), which runs persistent compute particles and atomic
splats into the feedback canvas for attractors, flames, fireworks and swarms,
Tier L (`lines: Some(...)`), which renders instanced SDF line and shape
quads directly into the offscreen canvas before the care pass and limiter, or
Tier M (`mesh: Some(...)`), which renders depth-buffered instanced 3D triangle
meshes (`Depth32Float`) over the hack background before lines, the care pass
and the limiter, or Tier I (`pictures: Some(...)`), which hands the hack
pictures from the user's picture folder on a mipmapped texture array.
The care pass and the limiter run after it. That covers anything a pixel can
work out from time and position alone (fields, waves, fractals, tunnels,
raymarched 3D), continuous state fields, compute particle systems, curves
or geometric line art, depth-buffered 3D scenes and pictures from a folder.
The Departure Board shows a glyph atlas works too.

Most of xscreensaver is not like that. Its hacks draw onto a canvas that
keeps what was drawn, move thousands of particles, or render meshes. Each tier
below names what the renderer would gain to cover it.

| tier | needs | status |
|------|-------|--------|
| F | a fragment shader | works today |
| R | raymarching helpers in the prelude (SDFs, normals, soft light) | works today |
| S | state: ping-pong feedback textures that persist between frames | works today |
| P | particles: storage buffers and a compute pass | works today |
| L | lines and shapes: instanced quads with SDF edges | works today |
| M | meshes: vertex buffers and a depth buffer | works today |
| T | text: the glyph atlas the Departure Board already has | works today |
| I | an image source: a picture folder | works today |
| X | not ported (reason given) | |

## Rule one, applied to the catalog

- **Accumulating hacks (S) are the risky ones.** A canvas that keeps its
  marks is a still image by another name. Each S hack fades its history on a
  clock shorter than `max_dwell`, and the wear test has to run its state, not
  just its shader.
- **Hacks that draw and hold** (Maze, Penrose tiling filling in, Polyominoes)
  need a fade and a reset, or they are skipped.
- **Text hacks** fall under `text_rotate` (3 minutes) and must move. Rain and
  crawls move; terminals and fake crash screens do not.
- **Flashing.** Lightning, Hypnowheel, Greynetic and Popsquares flash or
  strobe. Layover skips strobing hacks for photosensitivity (listed under Not
  ported) instead of adding a flash cap.

## The catalog

### Fields, waves and tunnels (F)

Quasicrystal, Interference, Moire, Moire2, CWaves, Gflux, Marbling, Swirl,
Imsmap, Rorschach, Kaleidescope, Starfish, Halftone, Wormhole, Timetunnel,
Atunnel, Deepstars (Starfield is close already), Unknown Pleasures.

The easiest wave: each is a few dozen lines on today's renderer.

### Fractals and tilings (F, some R)

Julia, XLyap, Apollonian, Sierpinski, Sierpinski3D (R), Menger (R), Penrose,
Truchet, Voronoi, Hilbert, Celtic, CCurve, Lavalite and Metaballs (R).

### Orbits and attractors (S)

Flame, IFS, Hopalong, Strange, Thornbird, Discrete, Fiberlamp, Crystal, Coral.
They plot millions of points into a canvas that keeps them. On the GPU that is
a compute pass splatting into a feedback texture, faded each frame.

### Growth and automata (S)

Substrate, Cloudlife, Petri, Demon, RD-Bomb, Interaggregate, Intermomentary,
Vermiculate, Wander, Ant, Loop, Maze (with a fade), XFlame, Eruption,
Fireworkx, Pyro.

### Particles and swarms (P)

Galaxy, Grav, Fluidballs, Attraction, XRaySwarm, Anemotaxis, Flurry, GLSchool,
Euler2D, Whirlwindwarp, Bubbles, FuzzyFlakes, Swarm, Worm, Blaster.

### Curves and line art (L)

Qix, Lissie, Lisa, Lmorph, XSpirograph, Epicycle, Helix, Laser, Hypercube,
Polytopes, Hyperball, Rotor, Braid, Kumppa, Nerverot, Triangle, Vines,
Mountain.

### 3D scenes (M, some R)

Raymarchable: Superquadrics, Klein, Hypertorus, Moebius, Spheremonics,
MirrorBlob, GLKnots, Splodesic, Sphereeversion.

Meshes: Pipes, Gears, Molecule, Polyhedra, Hextrail, Cubenetic, CubeStack,
Boxed, GLPlanet, Atlantis, Engine, Pinion, Rubik, GLSnake, CityFlow,
Blocktube, Energystream, Skytentacles, Tronbit, Discoball, Crumbler,
Hydrostat, Peepers, Raverhoop, Nakagin, Chompytower, Squirtorus, Covid19.

### Text (T)

GLMatrix and XMatrix (rain), Starwars (crawl), Fontglide, FlipText, GLText,
Gibson, Unicode, Noseguy, Barcode. Phosphor and Apple2 are terminals that sit
still; they need scrolling and a short clock or they are skipped.

### Image hacks (I)

Distort, Ripples, Decayscreen, Spotlight, Zoom, Twang, Slip, BlitSpin,
Rotzoomer, FlipScreen3D, Jigsaw, GLSlideshow, Photopile, Tessellimage,
Carousel, Esper, Bumps, AnalogTV.

xscreensaver feeds these a grab of the desktop (`ext-image-copy-capture` or
`wlr-screencopy` on Wayland), which would show open windows to anyone walking
past. Layover never grabs the desktop: Tier I hacks read only from the
picture folder `[saver] images` or `[saver.immich]` (mutually exclusive), sit out
of the rotation when unset, empty or out of reach, and still run through the
care pass and the wear test. Guard's Lantern (after Spotlight) is the first,
and the template for the rest.

### Picture hacks (Tier I)

A picture hack sets `pictures: Some(Pictures { slots, hold_secs, fade_secs,
fill })` and gets the `pic_*` helpers in `hacks/pictures.wgsl` in every
function of its module (`hack`, `step_state` for a Tier S hack, `shape`,
`mesh_instance` and `mesh_surface`). `hacks/guards-lantern.wgsl` is the reference; copy it.

- **Where pictures come from.** `crates/layover-hacks/src/pictures.rs` and
  `crates/layover-hacks/src/immich.rs` read either `[saver] images` (searched
  with its subfolders for JPEG, PNG and WebP) or `[saver.immich]` (timeline
  images filtered by `people`, `albums` and `favorites`, fetched as `preview`
  thumbnails). Either source is shuffled once per run (no repeats until every
  one has had its turn) and decoded one ahead on a thread: turned upright from
  EXIF, transparency on black, stretched to a square layer (2048 texels for up
  to 2 slots, 1024 up to 8, 512 above, never more than the canvas needs) with
  a mip chain, the real aspect kept beside it. The wear test, the drawer's
  thumbnails and a picture hack asked for by name without a source get six
  generated test cards instead: made-up landscapes (four in daylight, a dusk
  and a night; two portrait and one square), bright enough to measure honestly
  and the same every time. A source that is set but can't be read shows
  nothing, and the saver gives the turn to another hack.
- **How they arrive.** Pictures come one at a time, numbered from 0 at the
  start of the hack's turn. Picture `k` sits in slot `k % slots` until
  picture `k + slots` takes it, so the last `slots` pictures are always on
  the GPU. The next arrives `hold_secs` after the last (later if a big file
  is still decoding, never sooner); `fill: true` fills every slot back to
  back first. `pic_newest()` is the latest, `pic_has(k)` says whether `k` is
  on the GPU, `pic_age(k, t)` how long ago it arrived, and `pic_crossfade(t)`
  eases 0 to 1 over `fade_secs` after each arrival.
- **Fitting one.** `pic_uv(k, p, center, height)` turns a canvas point into
  picture coordinates (0..1 across and up) for picture `k` drawn `height`
  canvas heights tall around `center`; its width follows its aspect.
  `pic_cover(k)` is the height that fills the canvas, `pic_contain(k)` the
  height that fits it whole. Rotate, warp or ray-cast `p` first for tilted
  prints, ripples or 3D cards.
- **Sampling.** `pic(k, uv, height)` is the filtered color, black outside the
  picture or when `k` isn't there. `height` picks the mip level so a small
  picture doesn't shimmer, and the border is antialiased. It never takes
  derivatives, so it works inside branches and loops and in vertex shaders.
  `pic_inside(k, uv, soft)` is a soft frame for vignettes and print borders.

What each family of image hacks needs from it:

| hacks | slots | uses |
|-------|-------|------|
| `Guard's Lantern` (after Spotlight) | 5, `fill: true` | tiles up to 4 gallery bays side-by-side on ultrawides so portraits fit full height and landscapes pan inside their bay, crossfading one bay at a time |
| Zoom, Distort, Ripples, Twang, Rotzoomer, Bumps, Esper, AnalogTV, BlitSpin, Tessellimage | 2 | one picture warped or lit in the fragment, crossfading to the next |
| Decayscreen, Slip | 2 | Tier S: `step_state` seeds from `pic()` and lets the state decay and smear |
| GLSlideshow | 2 | pan and zoom one picture, crossfade on `fade_secs` |
| FlipScreen3D, Jigsaw | 2 | Tier M quads or pieces whose `mesh_surface` samples `pic()` at `in.uv` (or ray-cast in `hack()`) |
| Photopile | 6 to 8, `fill: false` | each print a rotated rectangle of `pic_contain` size, newest on top, dropped in by `pic_age` |
| Carousel | 8 to 12, `fill: true` | a ring of Tier M cards, each its own picture: `mesh_instance` puts the picture's offset from `pic_newest()` in the instance color and `mesh_surface` reads it back |

Rule one for pictures: a picture is a still image, so every picture hack
keeps it moving (drift, zoom, a moving light, a turning card), keeps most of
the frame dark, and hands off before a photo can sit. The care pass turns
their hue like any other hack. A picture hack cannot also use the board or
Tier P particles (they share bind groups).

### Not ported (X)

- **BSOD**: fake crash screens, still text by design.
- **LCDScrub**: drives full white to "exercise" panels, which is the opposite
  of `max_drive`.
- **Webcollage**: pulls random images off the web.
- **Sonar**: pings the local network.
- **Lament, Flying Toasters, Pacman**: built on someone else's film, product
  or game.
- **Lightning, Hypnowheel, Greynetic, Popsquares**: flash or strobe; skipped
  for photosensitivity.
