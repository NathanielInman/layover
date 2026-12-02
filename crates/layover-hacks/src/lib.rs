//! Layover's hacks and the renderer that draws them under rule one.

pub mod board;
pub mod gpu;
pub mod immich;
pub mod mesh;
pub mod pictures;
pub mod polyhedra;
pub mod renderer;
pub mod text;
pub mod thumbs;
pub mod wear;

pub use mesh::{GearSpec, MeshData, MeshSource, MeshVertex};

/// Configuration for a Tier S stateful hack (ping-pong `rgba16f` feedback).
#[derive(Clone, Copy, Debug)]
pub struct Feedback {
    /// Exponential fade time constant in seconds (`g.fade = exp(-step_dt / fade_secs)`).
    /// History decays at the same real-time rate at any frame rate (60/30/15/1 fps).
    /// `0.0` disables decay (`g.fade = 1.0`), used only in negative wear tests.
    pub fade_secs: f32,
    /// Target simulation steps per second (e.g. 60.0 for PDEs, 1.0 for 1-step trails).
    pub step_hz: f32,
    /// Hard cap on substeps per `draw_canvas` call (keeps 1 fps wear tests fast on lavapipe).
    pub max_steps: u32,
    /// Optional cap on state texture height in pixels (`None` uses the full offscreen size).
    pub max_height: Option<u32>,
    /// Whether `state_tex` wraps toroidally (`Repeat`) or clamps (`ClampToEdge`).
    pub wrap: bool,
}

/// Configuration for a Tier P compute particle hack (storage buffer + atomic splat
/// pass resolved into the Tier S ping-pong `rgba16f` feedback canvas).
#[derive(Clone, Copy, Debug)]
pub struct Particles {
    /// Number of persistent particles in the GPU storage buffer (`array<Particle>`).
    pub count: u32,
}

/// Blend mode for Tier L instanced lines and shapes drawn onto the offscreen canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineBlend {
    /// Premultiplied alpha (`src + dst * (1 - src.a)`): later instances paint over earlier
    /// ones, while outer halos add optically without darkening strokes behind them.
    Alpha,
    /// Additive (`src + dst`): overlapping strokes accumulate glow like a phosphor vector CRT.
    Add,
    /// Per-channel maximum (`max(src, dst)`): seamless round-capped polyline joins without bright knots.
    Max,
}

/// Configuration for a Tier L instanced line/shape hack (`shape(idx, t)` rendered as
/// instanced SDF quads into the offscreen target before the limiter and care pass).
#[derive(Clone, Copy, Debug)]
pub struct Lines {
    /// Number of primitive instances evaluated by `shape(idx, t)` each frame.
    pub count: u32,
    /// How primitives blend onto the offscreen target (and over `hack(p, t)`).
    pub blend: LineBlend,
}

/// Face culling mode for Tier M depth-buffered meshes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshCull {
    /// Cull back faces (standard closed manifolds).
    Back,
    /// Render both sides of every triangle (open ribbons or double-sided shells).
    None,
}

/// One indexed mesh source drawn with `instances` instanced transforms.
#[derive(Clone, Copy, Debug)]
pub struct MeshDraw {
    pub mesh: MeshSource,
    pub instances: u32,
}

/// Configuration for a Tier M depth-buffered 3D mesh hack (`mesh_camera(t)`, `mesh_instance(draw, inst, t)`).
#[derive(Clone, Copy, Debug)]
pub struct Mesh {
    pub draws: &'static [MeshDraw],
    pub cull: MeshCull,
}

/// Configuration for a Tier I picture hack: pictures from `[saver] images`
/// (never the desktop) on a texture array, with the `pic_*` helpers in
/// `hacks/pictures.wgsl`. Pictures arrive one at a time: picture `k` (0, 1,
/// 2, ... in this hack's turn) lives in slot `k % slots` until picture
/// `k + slots` takes its place.
#[derive(Clone, Copy, Debug)]
pub struct Pictures {
    /// How many of the newest pictures stay on the GPU (1 to
    /// [`pictures::MAX_SLOTS`]): 2 lets one crossfade into the next, more
    /// lets a hack show several at once (a pile, a carousel).
    pub slots: u32,
    /// Seconds each picture leads before the next arrives. A slow folder
    /// can make it longer, never shorter.
    pub hold_secs: f32,
    /// Seconds `pic_crossfade(t)` takes to go from 0 to 1 after a picture
    /// arrives; 0 cuts.
    pub fade_secs: f32,
    /// Fill every slot back to back at the start of the turn instead of one
    /// per `hold_secs` (a carousel starts full; a pile builds up).
    pub fill: bool,
}

/// A hack: a WGSL `hack(p, t)` function and what the renderer needs to know
/// about it.
#[derive(Debug)]
pub struct Hack {
    pub id: &'static str,
    pub name: &'static str,
    /// One line for `layover hacks`.
    pub about: &'static str,
    /// Text-heavy hacks hand off after `care.text_rotate` and get Tier T:
    /// the board's dot font and Layover's own lines (`hacks/text.wgsl`).
    pub text_heavy: bool,
    /// Whether the care pass turns its hue. A hack whose colors carry
    /// meaning turns its own neutral colors instead.
    pub hue_turn: bool,
    /// Reads the Departure Board's cells (the board binding).
    pub board: bool,
    /// Uses the Tier R raymarch helpers (`rm_march`, `rm_normal`, `rm_ao`, `rm_shadow`).
    pub raymarch: bool,
    /// Uses Tier S ping-pong `rgba16f` feedback textures (`step_state`).
    pub feedback: Option<Feedback>,
    /// Uses Tier P persistent compute particles and atomic splats (`step_particle`, `resolve_state`).
    pub particles: Option<Particles>,
    /// Uses Tier L instanced SDF line/shape quads (`shape(idx, t)`).
    pub lines: Option<Lines>,
    /// Uses Tier M depth-buffered 3D meshes (`mesh_camera`, `mesh_instance`).
    pub mesh: Option<Mesh>,
    /// Uses Tier I pictures from `[saver] images` (`pic`, `pic_uv`,
    /// `pic_crossfade`). Sits out of the rotation without a picture folder.
    pub pictures: Option<Pictures>,
    pub source: &'static str,
}

/// Valence Spin: one sphere per atom and one cylinder per stick, sized for
/// its largest structure (the buckyball's 60 atoms and 90 bonds).
const VALENCE_SPIN_DRAWS: &[MeshDraw] = &[
    MeshDraw { mesh: MeshSource::Sphere, instances: 60 },
    MeshDraw { mesh: MeshSource::Cylinder, instances: 90 },
];

/// Far Meridian's globe: fine enough that a planet half the screen tall keeps a round limb.
fn far_meridian_globe() -> MeshData {
    mesh::sphere(144, 72)
}

/// Hive Wire: one bar per neighbor pair (three per slot of a 49 by 49
/// axial grid) and one stud per slot.
const HIVE_WIRE_DRAWS: &[MeshDraw] = &[
    MeshDraw { mesh: MeshSource::Cube, instances: 49 * 49 * 3 },
    MeshDraw { mesh: MeshSource::HexPrism, instances: 49 * 49 },
];

/// One of Gear Train's gears: its draws go one per size, in the order its
/// WGSL names them, then the axles.
const fn train_gear(teeth: u32, spokes: u32, internal: bool) -> MeshSource {
    MeshSource::Involute(GearSpec { teeth, width: 4.0, spokes, internal })
}

pub const HACKS: &[Hack] = &[
    Hack {
        id: "night-mail",
        name: "Night Mail",
        about: "A mail train crosses dark hills while the moon climbs across the sky.",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/night-mail.wgsl"),
    },
    Hack {
        id: "frost-aurora",
        name: "Frost Aurora",
        about: "Frost, green and purple curtains over black mountains.",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/frost-aurora.wgsl"),
    },
    Hack {
        id: "signal-lamps",
        name: "Signal Lamps",
        about: "Out-of-focus yard lamps drifting in the dark, a few of them blinking.",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/signal-lamps.wgsl"),
    },
    Hack {
        id: "starfield",
        name: "Starfield",
        about: "The classic flight through the stars, rebuilt for 32:9.",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/starfield.wgsl"),
    },
    Hack {
        id: "menger-vault",
        name: "Menger Vault",
        about: "An endless vaulted Menger sponge curving through the dark (after Menger by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: true,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/menger-vault.wgsl"),
    },
    Hack {
        id: "quasi-lattice",
        name: "Quasi Lattice",
        about: "Shifting aperiodic crystal tilings from interfering plane waves (after Quasicrystal by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/quasi-lattice.wgsl"),
    },
    Hack {
        id: "ripple-tank",
        name: "Ripple Tank",
        about: "Rings from drifting sources cross into shifting interference bands (after Interference by Hannu Mallat).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/ripple-tank.wgsl"),
    },
    Hack {
        id: "moire-loom",
        name: "Moire Loom",
        about: "Overlapping optical rulings weave shifting watered-silk interference bands (after Moire and Moire2 by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/moire-loom.wgsl"),
    },
    Hack {
        id: "julia-filigree",
        name: "Julia Filigree",
        about: "Luminous Julia-set filaments morphing across the dark (after Julia by Sean McCullough).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/julia-filigree.wgsl"),
    },
    Hack {
        id: "prism-barrel",
        name: "Prism Barrel",
        about: "Stained-glass shards and sweeping arcs tumbling through shifting mirror chambers (after Kaleidescope by Ron Tapia).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/prism-barrel.wgsl"),
    },
    Hack {
        id: "helix-tunnel",
        name: "Helix Tunnel",
        about: "Curving helical ribs, vortex bands and rushing starlight (after Atunnel by Roman Podobedov, Timetunnel by Sean Brennan and Wormhole by Jon Rafkind).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/helix-tunnel.wgsl"),
    },
    Hack {
        id: "pulsar-ridge",
        name: "Pulsar Ridge",
        about: "Hidden-line pulsar ridgelines scrolling across the dark (after Unknown Pleasures by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/pulsar-ridge.wgsl"),
    },
    Hack {
        id: "truchet-weave",
        name: "Truchet Weave",
        about: "Multi-scale interlaced Truchet arcs and chevron ribbons weaving across the dark (after Truchet by Adrian Likins).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/truchet-weave.wgsl"),
    },
    Hack {
        id: "voronoi-glass",
        name: "Voronoi Glass",
        about: "Drifting Voronoi cells with beveled crystal borders, faceted glass interiors and glowing nuclei (after Voronoi by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/voronoi-glass.wgsl"),
    },
    Hack {
        id: "apollonian-lace",
        name: "Apollonian Lace",
        about: "Nested tangent Apollonian circles and Mobius-drifting Descartes rings across the dark (after Apollonian by Allan R. Wilks and David Bagley).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/apollonian-lace.wgsl"),
    },
    Hack {
        id: "marble-vein",
        name: "Marble Vein",
        about: "Domain-warped marble veins and combed ebru ink ribbons folding across the dark (after Marbling by Jamie Zawinski and Dave Odell).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/marble-vein.wgsl"),
    },
    Hack {
        id: "flux-grid",
        name: "Flux Grid",
        about: "Undulating 3D wave-lattice canopy with wireframe ribs, faceted tiles and rolling sinusoidal swells across the dark (after Gflux by Josiah Pease and CWaves by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/flux-grid.wgsl"),
    },
    Hack {
        id: "lava-drift",
        name: "Lava Drift",
        about: "Buoyant 3D molten wax columns rising, merging into stretched necks and pinching apart across the dark (after Lavalite by Jamie Zawinski and Metaballs by W.P. van Paassen).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: true,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/lava-drift.wgsl"),
    },
    Hack {
        id: "klein-fold",
        name: "Klein Fold",
        about: "Sculptural 3D manifolds drifting and morphing across the dark between superquadrics, figure-8 Klein bottles and 4D hypertori (after Superquadrics by Ed Mackey, Klein and Hypertorus by Carsten Steger).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: true,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/klein-fold.wgsl"),
    },
    Hack {
        id: "reagent-bloom",
        name: "Reagent Bloom",
        about: "Reaction-diffusion waves, curling spirals and coral blooms drifting across the dark (after RD-Bomb by Scott Draves).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 3.5,
            step_hz: 90.0,
            max_steps: 12,
            max_height: Some(240),
            wrap: true,
        }),
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/reagent-bloom.wgsl"),
    },
    Hack {
        id: "fault-strata",
        name: "Fault Strata",
        about: "Growing crystalline cracks halting in T-junctions with one-sided watercolor sand strata drifting across the dark (after Substrate by Jared Tarbell and Mike Kershaw).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 6.8,
            step_hz: 50.0,
            max_steps: 15,
            max_height: Some(240),
            wrap: true,
        }),
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/fault-strata.wgsl"),
    },
    Hack {
        id: "ember-plume",
        name: "Ember Plume",
        about: "Buoyant curling flames, glowing ember beds and drifting cinders rising across the dark (after XFlame by Carsten Haitzler).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 2.8,
            step_hz: 18.0,
            max_steps: 10,
            max_height: Some(240),
            wrap: true,
        }),
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/ember-plume.wgsl"),
    },
    Hack {
        id: "spore-cloud",
        name: "Spore Cloud",
        about: "Competing cellular-automaton colonies and age-limited Life clouds blooming, colliding and fading across the dark (after Cloudlife by Don Marti and Petri by Dan Bornstein).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 2.6,
            step_hz: 10.0,
            max_steps: 10,
            max_height: Some(96),
            wrap: true,
        }),
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/spore-cloud.wgsl"),
    },
    Hack {
        id: "crystal-reef",
        name: "Crystal Reef",
        about: "Branching coral dendrites and faceted frost crystals accreting and dissolving across the dark (after Coral by Frederick Roeber and Crystal by Jouk Jansen).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 5.8,
            step_hz: 14.0,
            max_steps: 14,
            max_height: Some(160),
            wrap: true,
        }),
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/crystal-reef.wgsl"),
    },
    Hack {
        id: "flame-veil",
        name: "Flame Veil",
        about: "Luminous iterated-function fractal flames and drifting IFS attractors woven across the dark (after Flame by Scott Draves and Patrick Naughton, and IFS by Pascal Massimino).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 0.22,
            step_hz: 30.0,
            max_steps: 1,
            max_height: Some(540),
            wrap: false,
        }),
        particles: Some(Particles { count: 16384 }),
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/flame-veil.wgsl"),
    },
    Hack {
        id: "star-shell",
        name: "Star Shell",
        about: "Aerial chrysanthemum, willow, ring and strobe firework shells climbing and bursting into drifting spark trails across the dark (after Fireworkx by Rony B. Chandran and Pyro by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 0.85,
            step_hz: 30.0,
            max_steps: 6,
            max_height: Some(540),
            wrap: false,
        }),
        particles: Some(Particles { count: 4096 }),
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/star-shell.wgsl"),
    },
    Hack {
        id: "tidal-spiral",
        name: "Tidal Spiral",
        about: "Colliding 3D spiral galaxies pulling luminous tidal bridges and orbital star streams across the dark (after Galaxy by Uli Siegmund, Harald Backert and Hubert Feyrer, and Grav by Greg Bowering).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 0.34,
            step_hz: 30.0,
            max_steps: 4,
            max_height: Some(540),
            wrap: false,
        }),
        particles: Some(Particles { count: 12288 }),
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/tidal-spiral.wgsl"),
    },
    Hack {
        id: "silk-flurry",
        name: "Silk Flurry",
        about: "Silky 3D plasma ribbons and luminous smoke tendrils streaming from orbiting sparks across the dark (after Flurry by Calum Robinson and Tobias Sargeant).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 0.22,
            step_hz: 60.0,
            max_steps: 4,
            max_height: Some(540),
            wrap: false,
        }),
        particles: Some(Particles { count: 12288 }),
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/silk-flurry.wgsl"),
    },
    Hack {
        id: "fluid-beads",
        name: "Fluid Beads",
        about: "Luminous fluid beads sloshing, colliding and cascading through tilting gravity chambers across the dark (after Fluidballs by Peter Birtles and Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 0.09,
            step_hz: 60.0,
            max_steps: 10,
            max_height: Some(540),
            wrap: false,
        }),
        particles: Some(Particles { count: 576 }),
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/fluid-beads.wgsl"),
    },
    Hack {
        id: "silver-shoal",
        name: "Silver Shoal",
        about: "Bioluminescent boid schools and darting swarms weaving, banking and scattering across the dark (after GLSchool by David C. Lambert and Swarm by Jeff Butterworth).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 0.21,
            step_hz: 60.0,
            max_steps: 8,
            max_height: Some(540),
            wrap: false,
        }),
        particles: Some(Particles { count: 640 }),
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/silver-shoal.wgsl"),
    },
    Hack {
        id: "wisp-swarm",
        name: "Wisp Swarm",
        about: "Translucent X-ray critter wakes and wind-casting scent seekers weaving glowing trails across the dark (after XRaySwarm by Chris Leger and Anemotaxis by Eugene Balkovsky).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: Some(Feedback {
            fade_secs: 0.52,
            step_hz: 60.0,
            max_steps: 8,
            max_height: Some(540),
            wrap: false,
        }),
        particles: Some(Particles { count: 512 }),
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/wisp-swarm.wgsl"),
    },
    Hack {
        id: "ribbon-trace",
        name: "Ribbon Trace",
        about: "Bouncing vector ribbons, hollow triads, twisted quads and gravity arcs fanning across the dark (after Qix by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: Some(Lines { count: 256, blend: LineBlend::Alpha }),
        mesh: None,
        pictures: None,
        source: include_str!("hacks/ribbon-trace.wgsl"),
    },
    Hack {
        id: "cycloid-rose",
        name: "Cycloid Rose",
        about: "Nested spirograph gears, Ptolemaic epicycle linkages and twin-pen guilloche rosettes drifting across the dark (after XSpirograph by Rohit Singh and Epicycle by James Youngman).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: Some(Lines { count: 544, blend: LineBlend::Max }),
        mesh: None,
        pictures: None,
        source: include_str!("hacks/cycloid-rose.wgsl"),
    },
    Hack {
        id: "hyper-cell",
        name: "Hyper Cell",
        about: "Four-dimensional regular polytopes rotating and turning inside out across the dark (after Hypercube by Joe Keane and Jamie Zawinski, and Polytopes by Carsten Steger).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: Some(Lines { count: 1440, blend: LineBlend::Max }),
        mesh: None,
        pictures: None,
        source: include_str!("hacks/hyper-cell.wgsl"),
    },
    Hack {
        id: "phase-knot",
        name: "Phase Knot",
        about: "Phase-drifting Lissajous loops, beaded harmonic worms, 3D knots and twisted phase ribbons across the dark (after Lissie by Alexander Jolk and Lisa by Caleb Cullen).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: Some(Lines { count: 960, blend: LineBlend::Max }),
        mesh: None,
        pictures: None,
        source: include_str!("hacks/phase-knot.wgsl"),
    },
    Hack {
        id: "conduit-run",
        name: "Conduit Run",
        about: "Glossy pipes laying themselves through a 3D lattice on ball joints and rounded elbows, then draining away for the next run (after Pipes by Marcelo F. Vianna).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: Some(Mesh {
            draws: &[
                MeshDraw { mesh: MeshSource::Cylinder, instances: 512 },
                MeshDraw { mesh: MeshSource::Sphere, instances: 512 },
            ],
            cull: MeshCull::Back,
        }),
        pictures: None,
        source: include_str!("hacks/conduit-run.wgsl"),
    },
    Hack {
        id: "valence-spin",
        name: "Valence Spin",
        about: "Ball-and-stick molecules tumbling across the dark, from benzene and caffeine to a buckyball and a salt crystal (after Molecule by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: Some(Mesh { draws: VALENCE_SPIN_DRAWS, cull: MeshCull::Back }),
        pictures: None,
        source: include_str!("hacks/valence-spin.wgsl"),
    },
    Hack {
        id: "facet-bloom",
        name: "Facet Bloom",
        about: "The uniform polyhedra, Platonic, Archimedean, snub and stellated, tumbling across the dark and each growing out of the last (after Polyhedra by Zvi Har'El and Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: Some(Mesh { draws: polyhedra::MESH_DRAWS, cull: MeshCull::None }),
        pictures: None,
        source: include_str!("hacks/facet-bloom.wgsl"),
    },
    Hack {
        id: "far-meridian",
        name: "Far Meridian",
        about: "Procedural worlds turning through day and night as they drift across the dark: seas and cities, rust deserts, ice, ringed giants and lava (after GLPlanet by David Konerding).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: Some(Mesh {
            draws: &[
                MeshDraw { mesh: MeshSource::Custom(far_meridian_globe), instances: 1 },
                MeshDraw { mesh: MeshSource::Torus, instances: 1 },
            ],
            cull: MeshCull::Back,
        }),
        pictures: None,
        source: include_str!("hacks/far-meridian.wgsl"),
    },
    Hack {
        id: "hive-wire",
        name: "Hive Wire",
        about: "Glowing wires crawl cell to cell across a slowly turning honeycomb, branching out from a few sparks and fading behind their own front (after Hextrail by Jamie Zawinski).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: Some(Mesh { draws: HIVE_WIRE_DRAWS, cull: MeshCull::Back }),
        pictures: None,
        source: include_str!("hacks/hive-wire.wgsl"),
    },
    Hack {
        id: "gear-train",
        name: "Gear Train",
        about: "Involute gears meshing in an open trio, a planetary set and a compound train, tumbling slowly as they drift across the dark (after Gears by Jamie Zawinski, after Brian Paul's glxgears).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: Some(Mesh {
            draws: &[
                MeshDraw { mesh: train_gear(12, 0, false), instances: 2 },
                MeshDraw { mesh: train_gear(18, 3, false), instances: 4 },
                MeshDraw { mesh: train_gear(24, 4, false), instances: 2 },
                MeshDraw { mesh: train_gear(36, 5, false), instances: 2 },
                MeshDraw { mesh: train_gear(54, 0, true), instances: 1 },
                MeshDraw { mesh: MeshSource::Cylinder, instances: 4 },
            ],
            cull: MeshCull::Back,
        }),
        pictures: None,
        source: include_str!("hacks/gear-train.wgsl"),
    },
    Hack {
        id: "guards-lantern",
        name: "Guard's Lantern",
        about: "A guard's lantern searches a dark platform, and your pictures show only where its light falls (after Spotlight by Rick Schultz).",
        text_heavy: false,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: Some(Pictures { slots: 5, hold_secs: 20.0, fade_secs: 4.0, fill: true }),
        source: include_str!("hacks/guards-lantern.wgsl"),
    },
    Hack {
        id: "departure-board",
        name: "Departure Board",
        about: "Split-flap rows from the other tools on the desk: states and counts, never titles.",
        text_heavy: true,
        hue_turn: false,
        board: true,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/departure-board.wgsl"),
    },
    Hack {
        id: "cipher-rain",
        name: "Cipher Rain",
        about: "Strands of signal marks raining down columns at five depths as the camera drifts between them (after GLMatrix and XMatrix by Jamie Zawinski).",
        text_heavy: true,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/cipher-rain.wgsl"),
    },
    Hack {
        id: "dispatch-crawl",
        name: "Dispatch Crawl",
        about: "A dispatch from the night line crawling up a plane tipped back toward the stars and fading into the distance (after Starwars by Jamie Zawinski and Claudio Matsuoka).",
        text_heavy: true,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/dispatch-crawl.wgsl"),
    },
    Hack {
        id: "word-drift",
        name: "Word Drift",
        about: "Short lines from the night line gliding in letter by letter, bobbing for a moment and peeling away to make room for the next (after Fontglide by Jamie Zawinski).",
        text_heavy: true,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/word-drift.wgsl"),
    },
    Hack {
        id: "turntable",
        name: "Turntable",
        about: "Station notices whose lines spin on their own axes one after another to turn the page (after FlipText by Jamie Zawinski).",
        text_heavy: true,
        hue_turn: true,
        board: false,
        raymarch: false,
        feedback: None,
        particles: None,
        lines: None,
        mesh: None,
        pictures: None,
        source: include_str!("hacks/turntable.wgsl"),
    },
];

pub fn find(id: &str) -> Option<&'static Hack> {
    HACKS.iter().find(|h| h.id == id)
}

/// Seconds of fade through black between hacks, and in at the start.
pub const FADE: f32 = 1.5;

/// The hack on screen `elapsed` seconds into a run, and how far it has
/// faded in (0 to 1). Hacks take turns for `care.rotate` each, text-heavy
/// ones for `care.text_rotate` (rule four).
pub fn showing(
    hacks: &[&'static Hack],
    care: &layover_core::config::Care,
    elapsed: f32,
) -> (&'static Hack, f32) {
    let spans: Vec<f32> = hacks
        .iter()
        .map(|h| {
            if h.text_heavy { care.text_rotate.0 } else { care.rotate.0 }.as_secs_f32().max(30.0)
        })
        .collect();
    let cycle: f32 = spans.iter().sum();
    let mut at = elapsed % cycle.max(1.0);
    for (hack, span) in hacks.iter().zip(&spans) {
        if at < *span {
            let fade_in = (at / FADE).min(1.0);
            let fade_out = ((span - at) / FADE).min(1.0);
            let start = (elapsed / FADE).min(1.0);
            let fade = if hacks.len() > 1 { fade_in.min(fade_out) } else { 1.0 };
            return (hack, fade.min(start));
        }
        at -= span;
    }
    (hacks[0], 1.0)
}

/// How many turns had begun `elapsed` seconds into a run of `hacks`: the
/// one on screen counts.
pub fn turns(hacks: &[&'static Hack], care: &layover_core::config::Care, elapsed: f32) -> usize {
    if hacks.is_empty() {
        return 0;
    }
    let spans: Vec<f32> = hacks
        .iter()
        .map(|h| {
            if h.text_heavy { care.text_rotate.0 } else { care.rotate.0 }.as_secs_f32().max(30.0)
        })
        .collect();
    let cycle: f32 = spans.iter().sum::<f32>().max(1.0);
    let rounds = (elapsed / cycle).floor().max(0.0) as usize;
    let mut at = elapsed.max(0.0) % cycle;
    let mut i = 0;
    while i + 1 < spans.len() && at >= spans[i] {
        at -= spans[i];
        i += 1;
    }
    rounds * hacks.len() + i + 1
}

/// The rotation for a `[saver] hacks` list: every hack when empty. Unknown
/// ids come back as errors so the config check can name them.
pub fn rotation(ids: &[String]) -> Result<Vec<&'static Hack>, String> {
    if ids.is_empty() {
        return Ok(HACKS.iter().collect());
    }
    ids.iter()
        .map(|id| {
            find(id).ok_or_else(|| format!("no hack called `{id}` (`layover hacks` lists them)"))
        })
        .collect()
}

/// The order the saver runs under `[saver]`: `hacks` (every hack when
/// empty) without `skip`, and each `often` hack a second time half a round
/// after the first. Picture hacks join when `saver.images` is set. Ids no
/// hack has (a typo, or a hack a later release renamed) are passed over and
/// named by [`unknown_ids`]; a rotation left empty is an error.
/// Reads no files: see [`run_order_with`] for a folder that is out of reach.
pub fn run_order(saver: &layover_core::config::Saver) -> Result<Vec<&'static Hack>, String> {
    run_order_with(saver, true)
}

/// Ids in `[saver]` that no hack has, worded for the log and the checks.
pub fn unknown_ids(saver: &layover_core::config::Saver) -> Vec<String> {
    [("hacks", &saver.hacks), ("skip", &saver.skip), ("often", &saver.often)]
        .into_iter()
        .flat_map(|(key, ids)| {
            ids.iter().filter(|id| find(id).is_none()).map(move |id| {
                format!("saver.{key}: no hack called `{id}` (`layover hacks` lists them)")
            })
        })
        .collect()
}

/// [`run_order`] given whether the picture folder had pictures when it was
/// last looked at. Without them the picture hacks sit out, unless nothing
/// else is in the rotation.
pub fn run_order_with(
    saver: &layover_core::config::Saver,
    pictures: bool,
) -> Result<Vec<&'static Hack>, String> {
    let known: Vec<&'static Hack> = saver.hacks.iter().filter_map(|id| find(id)).collect();
    let base = if known.is_empty() { HACKS.iter().collect() } else { known };
    let base: Vec<_> = base.into_iter().filter(|h| !saver.skip.iter().any(|s| s == h.id)).collect();
    if base.is_empty() {
        return Err("every hack is left out (saver.skip): keep at least one in the rotation".into());
    }
    // Picture hacks sit out without pictures to show.
    let plain: Vec<_> = base.iter().copied().filter(|h| h.pictures.is_none()).collect();
    let base = if !saver.has_picture_source() {
        if plain.is_empty() {
            return Err("only picture hacks are in the rotation and neither saver.images nor \
                        saver.immich.url is set: set a picture source or keep another hack in the rotation"
                .into());
        }
        plain
    } else if pictures || plain.is_empty() {
        base
    } else {
        plain
    };
    let n = base.len();
    // A second turn half a round later; with fewer than three hacks it would
    // follow its own first turn, so a star changes nothing there.
    let mut keyed: Vec<(f32, &'static Hack)> =
        base.iter().enumerate().map(|(i, h)| (i as f32, *h)).collect();
    if n >= 3 {
        for (i, h) in base.iter().enumerate() {
            if saver.often.iter().any(|o| o == h.id) {
                keyed.push((((i + n / 2) % n) as f32 + 0.5, *h));
            }
        }
    }
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(keyed.into_iter().map(|(_, h)| h).collect())
}

/// The family a hack belongs to, from what the renderer gives it: the
/// drawer's filter chips.
pub fn kind(h: &Hack) -> &'static str {
    if h.pictures.is_some() {
        "Pictures"
    } else if h.board || h.text_heavy {
        "Text"
    } else if h.mesh.is_some() || h.raymarch {
        "3D"
    } else if h.particles.is_some() {
        "Particles"
    } else if h.feedback.is_some() {
        "Growth"
    } else if h.lines.is_some() {
        "Lines"
    } else {
        "Fields"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saver(skip: &[&str], often: &[&str]) -> layover_core::config::Saver {
        layover_core::config::Saver {
            skip: skip.iter().map(|s| s.to_string()).collect(),
            often: often.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn skipped_hacks_leave_and_starred_ones_come_twice_half_a_round_apart() {
        let all = run_order(&saver(&[], &[])).unwrap();
        let order = run_order(&saver(&["starfield"], &[])).unwrap();
        assert_eq!(order.len(), all.len() - 1);
        assert!(order.iter().all(|h| h.id != "starfield"));
        let order = run_order(&saver(&[], &["night-mail"])).unwrap();
        let at: Vec<_> = order
            .iter()
            .enumerate()
            .filter(|(_, h)| h.id == "night-mail")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(at.len(), 2);
        let gap = at[1] - at[0];
        assert!(
            gap.abs_diff(order.len() / 2) <= 1,
            "half a round apart: {at:?} of {}",
            order.len()
        );
    }

    #[test]
    fn the_rotation_never_empties_and_names_unknown_ids() {
        let every: Vec<&str> = HACKS.iter().map(|h| h.id).collect();
        assert!(run_order(&saver(&every, &[])).unwrap_err().contains("keep at least one"));
        // A hack that was renamed must not cost the saver.
        let all = run_order(&saver(&[], &[])).unwrap();
        let odd = saver(&["nope"], &["gone"]);
        assert_eq!(run_order(&odd).unwrap().len(), all.len());
        let told = unknown_ids(&odd);
        assert_eq!(told.len(), 2);
        assert!(told[0].contains("skip") && told[0].contains("nope"), "{told:?}");
        let only = layover_core::config::Saver { hacks: vec!["gone".into()], ..Default::default() };
        assert_eq!(run_order(&only).unwrap().len(), all.len());
    }

    #[test]
    fn turns_count_the_hack_on_screen() {
        let care = layover_core::config::Care::default();
        let all = rotation(&[]).unwrap();
        assert_eq!(turns(&all, &care, 0.0), 1);
        assert_eq!(turns(&all, &care, 601.0), 2);
        let text = all.iter().filter(|h| h.text_heavy).count();
        let cycle: f32 = (all.len() - text) as f32 * 600.0 + text as f32 * 180.0;
        assert_eq!(turns(&all, &care, cycle + 1.0), all.len() + 1);
    }

    #[test]
    fn every_hack_has_a_family() {
        for h in HACKS {
            assert!(
                ["Text", "3D", "Particles", "Growth", "Lines", "Fields", "Pictures"]
                    .contains(&kind(h))
            );
        }
        assert_eq!(kind(find("departure-board").unwrap()), "Text");
    }

    #[test]
    fn ids_are_unique_and_kebab_case() {
        for (i, h) in HACKS.iter().enumerate() {
            assert!(h.id.chars().all(|c| c.is_ascii_lowercase() || c == '-'), "{}", h.id);
            assert!(HACKS[i + 1..].iter().all(|o| o.id != h.id), "duplicate {}", h.id);
        }
    }

    #[test]
    fn hacks_take_turns_and_fade_through_black() {
        let care = layover_core::config::Care::default();
        let all = rotation(&[]).unwrap();
        let first_text = all.iter().position(|h| h.text_heavy).unwrap();
        let before_board = first_text as f32;
        assert_eq!(showing(&all, &care, 0.0).1, 0.0, "a run fades in");
        let (h, fade) = showing(&all, &care, 60.0);
        assert_eq!((h.id, fade), (all[0].id, 1.0));
        assert_eq!(showing(&all, &care, 601.0).0.id, all[1].id, "the second hack after 10m");
        assert!(showing(&all, &care, 599.5).1 < 1.0, "fading out before the hand-off");
        assert_eq!(
            showing(&all, &care, before_board * 600.0 + 60.0).0.id,
            all[first_text].id,
            "the first text-heavy hack after the non-text hacks"
        );
        assert_eq!(
            showing(&all, &care, before_board * 600.0 + 180.0 + 60.0).0.id,
            all[(first_text + 1) % all.len()].id,
            "and the next one after its 3m (care.text_rotate)"
        );
    }

    #[test]
    fn rotation_defaults_to_every_hack_and_names_unknown_ones() {
        assert_eq!(rotation(&[]).unwrap().len(), HACKS.len());
        assert_eq!(rotation(&["starfield".into()]).unwrap()[0].id, "starfield");
        assert!(rotation(&["nope".into()]).unwrap_err().contains("nope"));
    }

    #[test]
    fn particle_hacks_require_feedback_and_nonzero_count() {
        for h in HACKS {
            if let Some(p) = h.particles {
                assert!(h.feedback.is_some(), "{} uses particles without feedback", h.id);
                assert!(p.count > 0, "{} has zero particles", h.id);
                assert!(!h.board, "{} mixes board and particles", h.id);
            }
        }
    }

    #[test]
    fn line_hacks_require_nonzero_count() {
        for h in HACKS {
            if let Some(l) = h.lines {
                assert!(l.count > 0, "{} has zero line instances", h.id);
            }
        }
    }

    #[test]
    fn picture_hacks_sit_out_without_a_picture_folder() {
        let pictured: Vec<_> = HACKS.iter().filter(|h| h.pictures.is_some()).collect();
        assert!(!pictured.is_empty(), "the reference picture hack is registered");
        let order = run_order(&saver(&[], &[])).unwrap();
        assert!(order.iter().all(|h| h.pictures.is_none()), "no folder, no picture hacks");
        let only: Vec<String> = pictured.iter().map(|h| h.id.to_string()).collect();
        let lone = layover_core::config::Saver { hacks: only.clone(), ..Default::default() };
        assert!(run_order(&lone).unwrap_err().contains("saver.images"));

        // Set, whether or not it can be reached: run_order reads no files.
        let with =
            layover_core::config::Saver { images: "/nowhere/at/all".into(), ..Default::default() };
        let order = run_order(&with).unwrap();
        for h in &pictured {
            assert!(order.iter().any(|o| o.id == h.id), "{} joins with a folder", h.id);
        }
        let without = run_order_with(&with, false).unwrap();
        assert!(without.iter().all(|h| h.pictures.is_none()), "out of reach: they sit out");
        let lone = layover_core::config::Saver { hacks: only.clone(), ..with };
        let left = run_order_with(&lone, false).unwrap();
        assert_eq!(left.len(), pictured.len(), "never an empty rotation");

        let with_immich = layover_core::config::Saver {
            immich: layover_core::config::Immich {
                url: "http://127.0.0.1:30041".into(),
                api_key: "k".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let order = run_order(&with_immich).unwrap();
        for h in &pictured {
            assert!(order.iter().any(|o| o.id == h.id), "{} joins with immich", h.id);
        }
        let without = run_order_with(&with_immich, false).unwrap();
        assert!(without.iter().all(|h| h.pictures.is_none()), "immich unreachable: they sit out");
    }

    #[test]
    fn picture_hacks_fit_the_slots_and_mix_with_nothing_that_takes_their_group() {
        for h in HACKS {
            if let Some(p) = h.pictures {
                assert!((1..=pictures::MAX_SLOTS).contains(&p.slots), "{} slots", h.id);
                assert!(p.hold_secs >= 1.0, "{} holds each picture at least a second", h.id);
                assert!(p.fade_secs >= 0.0 && p.fade_secs <= p.hold_secs, "{} fade", h.id);
                assert!(
                    !h.board && h.particles.is_none(),
                    "{} mixes pictures with board or particles",
                    h.id
                );
            }
        }
    }

    #[test]
    fn mesh_hacks_require_draws_and_nonzero_instances() {
        for h in HACKS {
            if let Some(m) = h.mesh {
                assert!(!m.draws.is_empty(), "{} has no mesh draws", h.id);
                for (i, d) in m.draws.iter().enumerate() {
                    assert!(d.instances > 0, "{} mesh draw {i} has zero instances", h.id);
                }
            }
        }
    }
}
