//! The renderer: one hack pass over the whole canvas, the limiter, and a
//! care pass per output. Rule one lives in `care.wgsl` and `limiter.wgsl`;
//! this file only feeds them.

use crate::board::BoardData;
use crate::mesh::MeshVertex;
use crate::pictures::{Deck, MAX_SLOTS, Picture};
use crate::{Hack, LineBlend, MeshCull};
use anyhow::{Result, anyhow};
use bytemuck::{Pod, Zeroable};
use layover_core::config::Care;
use std::collections::HashMap;

/// Care values the renderer applies, from `[care]`.
#[derive(Clone, Debug)]
pub struct CareSettings {
    pub drive: f32,
    pub max_average: f32,
    pub white: f32,
    /// Seconds per orbit; `None` when off.
    pub orbit_secs: Option<f64>,
    /// Seconds per turn of the hue wheel; `None` when off.
    pub hue_cycle_secs: Option<f64>,
}

impl CareSettings {
    pub fn from_config(c: &Care) -> Self {
        CareSettings {
            drive: c.max_drive,
            max_average: c.max_average,
            white: c.max_white,
            orbit_secs: c.orbit.duration().map(|d| d.as_secs_f64()),
            hue_cycle_secs: c.hue_cycle.duration().map(|d| d.as_secs_f64()),
        }
    }

    /// How far the frame orbits, in canvas pixels, for a canvas this tall.
    fn orbit_radius(canvas_h: f32) -> f32 {
        (canvas_h * 0.008).max(4.0)
    }

    /// The orbit offset at `phase` seconds: a slow figure eight.
    pub fn orbit(&self, phase: f64, canvas_h: f32) -> [f32; 2] {
        match self.orbit_secs {
            Some(period) => {
                let a = std::f64::consts::TAU * (phase / period);
                let r = Self::orbit_radius(canvas_h) as f64;
                [(r * a.sin()) as f32, (r * 0.6 * (2.0 * a + 1.0).sin()) as f32]
            }
            None => [0.0, 0.0],
        }
    }

    /// The hue angle at `phase` seconds, in radians.
    pub fn hue(&self, phase: f64) -> f32 {
        match self.hue_cycle_secs {
            Some(period) => (std::f64::consts::TAU * (phase / period).fract()) as f32,
            None => 0.0,
        }
    }
}

/// One frame's inputs.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub hack: &'static Hack,
    /// Hack time in seconds.
    pub t: f32,
    /// Care time in seconds (hue and orbit). The saver uses wall-clock time
    /// so each run starts somewhere new on the wheel.
    pub phase: f64,
    /// Seconds since the last frame, for the limiter.
    pub dt: f32,
    /// Per-run variation, 0..1.
    pub seed: f32,
}

/// Where an output sits on the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// x, y, width, height in canvas (logical) pixels.
    pub rect: [f32; 4],
    /// The output's buffer size in physical pixels.
    pub px: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    canvas: [f32; 2],
    target_size: [f32; 2],
    orbit: [f32; 2],
    time: f32,
    seed: f32,
    dt: f32,
    fade: f32,
    frame: f32,
    line_count: f32,
    mesh_draw: f32,
    mesh_count: f32,
    _pad: [f32; 2],
}

/// `Pictures` in `hacks/pictures.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PicsU {
    newest: f32,
    hold: f32,
    fade: f32,
    slots: f32,
    edge: f32,
    count: f32,
    _pad: [f32; 2],
    /// Per slot: aspect, arrival time, picture number, unused.
    slot: [[f32; 4]; MAX_SLOTS as usize],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Limit {
    drive: f32,
    max_average: f32,
    dt: f32,
    hue: f32,
    hue_on: f32,
    outputs: f32,
    canvas: [f32; 2],
    rects: [[f32; 4]; MAX_OUTPUTS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CareU {
    rect: [f32; 4],
    canvas: [f32; 2],
    px_to_canvas: [f32; 2],
    drive: f32,
    white: f32,
    hue: f32,
    hue_on: f32,
    fade: f32,
    aa_on: f32,
    _pad: [f32; 2],
}

/// How many outputs the limiter tells apart.
pub const MAX_OUTPUTS: usize = 16;

/// The WGSL the limiter and the care pass share.
const HUE: &str = include_str!("hue.wgsl");
const PRELUDE: &str = include_str!("hacks/prelude.wgsl");
const RAYMARCH: &str = include_str!("hacks/raymarch.wgsl");
const FEEDBACK: &str = include_str!("hacks/feedback.wgsl");
const PARTICLES: &str = include_str!("hacks/particles.wgsl");
const LINES: &str = include_str!("hacks/lines.wgsl");
const MESH: &str = include_str!("hacks/mesh.wgsl");
const TEXT: &str = include_str!("hacks/text.wgsl");
const PICTURES: &str = include_str!("hacks/pictures.wgsl");

/// Every shader a hack is built with besides its own: a change here changes
/// how every hack looks, so cached thumbnails key on it.
pub fn shared_source_key() -> String {
    [
        PRELUDE,
        RAYMARCH,
        FEEDBACK,
        PARTICLES,
        LINES,
        MESH,
        TEXT,
        PICTURES,
        crate::pictures::CARD_KEY,
        HUE,
        include_str!("limiter.wgsl"),
        include_str!("care.wgsl"),
    ]
    .concat()
        + &crate::board::font_wgsl()
        + &crate::text::text_wgsl()
}

/// The board binding, for hacks with `board: true`.
const BOARD_BINDING: &str = r#"
struct Board {
    cols: u32,
    rows: u32,
    shown: u32,
    pad: u32,
    changed: array<vec4<f32>, 3>,
    cells: array<u32, CELLS>,
};

@group(1) @binding(0) var<storage, read> board: Board;

fn board_changed(i: u32) -> f32 {
    return board.changed[i / 4u][i % 4u];
}
"#;
const STEP_MAIN: &str = r#"
@fragment
fn fs_step(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = pos.xy / g.target_size;
    let p = vec2<f32>(uv.x * aspect(), 1.0 - uv.y);
    let s = step_state(uv, p, g.time);
    return clamp(s, vec4<f32>(-100.0), vec4<f32>(100.0));
}
"#;
const PARTICLE_MAIN: &str = r#"
@compute @workgroup_size(64)
fn cs_particles(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= arrayLength(&particles)) {
        return;
    }
    step_particle(gid.x, g.time);
}
"#;
const RESOLVE_MAIN: &str = r#"
@compute @workgroup_size(8, 8)
fn cs_resolve(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = textureDimensions(state_out);
    if (gid.x >= dims.x || gid.y >= dims.y) {
        return;
    }
    let base = (gid.y * dims.x + gid.x) * 4u;
    let splat = vec4<f32>(
        f32(atomicExchange(&splat_buf[base + 0u], 0u)),
        f32(atomicExchange(&splat_buf[base + 1u], 0u)),
        f32(atomicExchange(&splat_buf[base + 2u], 0u)),
        f32(atomicExchange(&splat_buf[base + 3u], 0u)),
    ) / SPLAT_SCALE;
    let uv = (vec2<f32>(gid.xy) + 0.5) / vec2<f32>(dims);
    let p = vec2<f32>(uv.x * aspect(), 1.0 - uv.y);
    let next_s = resolve_state(uv, p, g.time, splat);
    let finite_s = select(vec4<f32>(0.0), next_s, next_s == next_s);
    let safe = clamp(finite_s, vec4<f32>(-1000.0), vec4<f32>(1000.0));
    textureStore(state_out, vec2<i32>(gid.xy), safe);
}
"#;
const HACK_MAIN: &str = r#"
@fragment
fn fs_hack(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let cp = pos.xy * (g.canvas / g.target_size) + g.orbit;
    let p = vec2<f32>(cp.x / g.canvas.y, 1.0 - cp.y / g.canvas.y);
    let c = hack(p, g.time);
    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;
const LINE_MAIN: &str = r#"
@vertex
fn vs_line(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> LineVsOut {
    return line_vertex(vi, shape(ii, g.time));
}

@fragment
fn fs_line(in: LineVsOut) -> @location(0) vec4<f32> {
    return line_fragment(in);
}
"#;
const MESH_MAIN: &str = r#"
@vertex
fn vs_mesh(v: MeshVertexIn, @builtin(instance_index) ii: u32) -> MeshVsOut {
    return mesh_vertex(v, mesh_camera(g.time), mesh_instance(mesh_draw_index(), ii, g.time));
}
"#;
const MESH_FRAGMENT: &str = r#"
@fragment
fn fs_mesh(in: MeshVsOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    return mesh_fragment(in, mesh_camera(g.time), front_facing);
}
"#;
/// For a Tier M hack that defines its own `mesh_surface`: it shades every
/// fragment itself (procedural surfaces, day and night sides) and may still
/// call `mesh_fragment` for the shared lighting.
const MESH_SURFACE_FRAGMENT: &str = r#"
@fragment
fn fs_mesh(in: MeshVsOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let c = mesh_surface(in, mesh_camera(g.time), front_facing);
    return vec4<f32>(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const STATE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MAX_SUBSTEPS: u32 = 32;
const PARTICLE_BYTES: u64 = 48;

struct Offscreen {
    view: wgpu::TextureView,
    size: [u32; 2],
    limiter_bg: wgpu::BindGroup,
}

struct StateTextures {
    views: [wgpu::TextureView; 2],
    clamp_bgs: [wgpu::BindGroup; 2],
    repeat_bgs: [wgpu::BindGroup; 2],
    resolve_out_bgs: [wgpu::BindGroup; 2],
    size: [u32; 2],
}

struct ParticleBuffers {
    particles: wgpu::Buffer,
    splat: wgpu::Buffer,
    bg: wgpu::BindGroup,
    count: u32,
    state_size: [u32; 2],
}

struct Slot {
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

struct DepthBuffer {
    view: wgpu::TextureView,
    size: [u32; 2],
}

struct MeshDrawRange {
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
    instances: u32,
}

struct MeshBuffers {
    vertex: wgpu::Buffer,
    index: wgpu::Buffer,
    draws: Vec<MeshDrawRange>,
}

struct MeshGlobals {
    buf: wgpu::Buffer,
    bg: wgpu::BindGroup,
    capacity: usize,
}

/// The pictures on the GPU for the picture hack on screen: a texture array
/// of `slots` square layers and where each picture came from.
struct PicRing {
    /// The hack whose turn this is; `None` after a reset starts it over.
    hack: Option<&'static str>,
    slots: u32,
    edge: u32,
    tex: wgpu::Texture,
    bg: wgpu::BindGroup,
    /// The latest picture to arrive this turn, -1 before the first.
    newest: i64,
    u: PicsU,
}

/// The layer size for a picture hack: about the canvas's longer side, less
/// for hacks that keep many pictures (each is shown smaller), never past
/// what the GPU allows.
fn picture_edge(slots: u32, off: [u32; 2], max_dim: u32) -> u32 {
    let cap = match slots {
        0..=2 => 2048,
        3..=8 => 1024,
        _ => 512,
    };
    off[0].max(off[1]).next_power_of_two().clamp(256, cap).min(max_dim.max(1))
}

/// `size` shrunk to fit a GPU whose textures go up to `max`, same shape.
fn fit_texture(size: [u32; 2], max: u32) -> [u32; 2] {
    let max = max.max(1) as f64;
    let k = (max / size[0].max(1) as f64).min(max / size[1].max(1) as f64).min(1.0);
    size.map(|s| ((s as f64 * k).round() as u32).max(1))
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    care: CareSettings,
    canvas: [f32; 2],
    /// Where the outputs sit on the canvas, for the limiter.
    outputs: Vec<[f32; 4]>,
    offscreen: Option<Offscreen>,
    hack_bgl: wgpu::BindGroupLayout,
    hack_layout: wgpu::PipelineLayout,
    hack_bg: wgpu::BindGroup,
    /// Hacks that read the Departure Board's cells get a second group.
    board_layout: wgpu::PipelineLayout,
    board_buf: wgpu::Buffer,
    board_bg: wgpu::BindGroup,
    /// Tier S feedback state ping-pong resources.
    feedback_bgl: wgpu::BindGroupLayout,
    feedback_hack_layout: wgpu::PipelineLayout,
    step_bgl: wgpu::BindGroupLayout,
    step_layout: wgpu::PipelineLayout,
    step_globals: wgpu::Buffer,
    step_stride: usize,
    step_bg: wgpu::BindGroup,
    step_pipes: HashMap<&'static str, wgpu::RenderPipeline>,
    /// Tier P compute particle & splat resolve resources.
    particle_bgl: wgpu::BindGroupLayout,
    resolve_out_bgl: wgpu::BindGroupLayout,
    particle_step_layout: wgpu::PipelineLayout,
    particle_resolve_layout: wgpu::PipelineLayout,
    particle_pipes: HashMap<&'static str, wgpu::ComputePipeline>,
    resolve_pipes: HashMap<&'static str, wgpu::ComputePipeline>,
    particles: Option<ParticleBuffers>,
    state_clamp_sampler: wgpu::Sampler,
    state_repeat_sampler: wgpu::Sampler,
    state: Option<StateTextures>,
    state_hack: Option<&'static str>,
    state_front: usize,
    state_frame: u64,
    state_needs_clear: bool,
    /// Cheap mode dims everything by this (1 otherwise).
    dim: f32,
    hack_pipes: HashMap<&'static str, wgpu::RenderPipeline>,
    line_pipes: HashMap<&'static str, wgpu::RenderPipeline>,
    /// Tier M depth-buffered 3D mesh resources.
    mesh_global_bgl: wgpu::BindGroupLayout,
    mesh_layout: wgpu::PipelineLayout,
    feedback_mesh_layout: wgpu::PipelineLayout,
    board_mesh_layout: wgpu::PipelineLayout,
    mesh_globals: Option<MeshGlobals>,
    mesh_pipes: HashMap<&'static str, wgpu::RenderPipeline>,
    mesh_buffers: HashMap<&'static str, MeshBuffers>,
    depth: Option<DepthBuffer>,
    /// Tier I pictures: where they come from and the ones on the GPU.
    pic_bgl: wgpu::BindGroupLayout,
    pic_sampler: wgpu::Sampler,
    pic_uniform: wgpu::Buffer,
    deck: Deck,
    pic_ring: Option<PicRing>,
    globals: wgpu::Buffer,
    limit: wgpu::Buffer,
    gain: wgpu::Buffer,
    limiter_bgl: wgpu::BindGroupLayout,
    limiter_measure: wgpu::ComputePipeline,
    limiter_ease: wgpu::ComputePipeline,
    limiter_sums: wgpu::Buffer,
    care_module: wgpu::ShaderModule,
    care_bgl: wgpu::BindGroupLayout,
    care_layout: wgpu::PipelineLayout,
    care_pipes: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    sampler: wgpu::Sampler,
    slots: HashMap<usize, Slot>,
    hue: f32,
    hue_on: bool,
    antialias: bool,
    aa_on: bool,
}

fn uniform_entry(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn storage_entry(
    binding: u32,
    vis: wgpu::ShaderStages,
    read_only: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, care: CareSettings) -> Renderer {
        let frag = wgpu::ShaderStages::FRAGMENT;
        let comp = wgpu::ShaderStages::COMPUTE;
        let uni = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;

        let globals = buffer(device, "globals", size_of::<Globals>() as u64, uni);
        let hack_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hack"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX | frag)],
        });
        let hack_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hack"),
            layout: &hack_bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let hack_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hack"),
            bind_group_layouts: &[Some(&hack_bgl)],
            immediate_size: 0,
        });
        let board_buf = buffer(
            device,
            "board",
            size_of::<BoardData>() as u64,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        queue.write_buffer(
            &board_buf,
            0,
            bytemuck::bytes_of(&BoardData::compose(&[], &[], "", &[])),
        );
        let board_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("board"),
            entries: &[storage_entry(0, frag, true)],
        });
        let board_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("board"),
            layout: &board_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: board_buf.as_entire_binding(),
            }],
        });
        let board_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("board hack"),
            bind_group_layouts: &[Some(&hack_bgl), Some(&board_bgl)],
            immediate_size: 0,
        });

        let globals_size = wgpu::BufferSize::new(size_of::<Globals>() as u64);
        let align = device.limits().min_uniform_buffer_offset_alignment.max(1) as usize;
        let step_stride = size_of::<Globals>().div_ceil(align) * align;
        let step_globals =
            buffer(device, "step_globals", (step_stride * MAX_SUBSTEPS as usize) as u64, uni);
        let frag_comp = frag | comp;
        let step_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("step"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: frag_comp,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: globals_size,
                },
                count: None,
            }],
        });
        let step_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("step"),
            layout: &step_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &step_globals,
                    offset: 0,
                    size: globals_size,
                }),
            }],
        });
        let feedback_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("feedback"),
            entries: &[
                texture_entry(0, frag_comp),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: frag_comp,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let feedback_hack_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("feedback hack"),
            bind_group_layouts: &[Some(&hack_bgl), Some(&feedback_bgl)],
            immediate_size: 0,
        });
        let step_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("step"),
            bind_group_layouts: &[Some(&step_bgl), Some(&feedback_bgl)],
            immediate_size: 0,
        });
        let particle_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particles"),
            entries: &[storage_entry(0, comp, false), storage_entry(1, comp, false)],
        });
        let resolve_out_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("resolve_out"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: comp,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: STATE_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            }],
        });
        let particle_step_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particle step"),
            bind_group_layouts: &[Some(&step_bgl), Some(&feedback_bgl), Some(&particle_bgl)],
            immediate_size: 0,
        });
        let particle_resolve_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("particle resolve"),
                bind_group_layouts: &[
                    Some(&step_bgl),
                    Some(&feedback_bgl),
                    Some(&particle_bgl),
                    Some(&resolve_out_bgl),
                ],
                immediate_size: 0,
            });
        let make_state_sampler = |label, mode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        };
        let state_clamp_sampler = make_state_sampler("state clamp", wgpu::AddressMode::ClampToEdge);
        let state_repeat_sampler = make_state_sampler("state repeat", wgpu::AddressMode::Repeat);

        let vert_frag = wgpu::ShaderStages::VERTEX | frag;
        let mesh_global_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh_globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: vert_frag,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: globals_size,
                },
                count: None,
            }],
        });
        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh"),
            bind_group_layouts: &[Some(&mesh_global_bgl)],
            immediate_size: 0,
        });
        let feedback_mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("feedback mesh"),
            bind_group_layouts: &[Some(&mesh_global_bgl), Some(&feedback_bgl)],
            immediate_size: 0,
        });
        let board_mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("board mesh"),
            bind_group_layouts: &[Some(&mesh_global_bgl), Some(&board_bgl)],
            immediate_size: 0,
        });

        let pic_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pictures"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: vert_frag,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: vert_frag,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                uniform_entry(2, vert_frag),
            ],
        });
        let pic_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pictures"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let pic_uniform = buffer(device, "pictures", size_of::<PicsU>() as u64, uni);

        let limit = buffer(device, "limit", size_of::<Limit>() as u64, uni);
        let gain = buffer(
            device,
            "gain",
            8,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        );
        let limiter_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("limiter"),
            entries: &[
                texture_entry(0, comp),
                uniform_entry(1, comp),
                storage_entry(2, comp, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: comp,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                storage_entry(4, comp, false),
            ],
        });
        // wgpu starts buffers at zero, and the ease pass leaves them there.
        let limiter_sums =
            buffer(device, "limiter sums", MAX_OUTPUTS as u64 * 8, wgpu::BufferUsages::STORAGE);
        let limiter_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("limiter"),
            source: wgpu::ShaderSource::Wgsl([HUE, include_str!("limiter.wgsl")].concat().into()),
        });
        let limiter_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("limiter"),
            bind_group_layouts: &[Some(&limiter_bgl)],
            immediate_size: 0,
        });
        let limiter_pass = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("limiter"),
                layout: Some(&limiter_layout),
                module: &limiter_module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let (limiter_measure, limiter_ease) = (limiter_pass("measure"), limiter_pass("ease"));

        let care_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("care"),
            source: wgpu::ShaderSource::Wgsl([HUE, include_str!("care.wgsl")].concat().into()),
        });
        let care_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("care"),
            entries: &[
                texture_entry(0, frag),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: frag,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                uniform_entry(2, frag),
                storage_entry(3, frag, true),
            ],
        });
        let care_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("care"),
            bind_group_layouts: &[Some(&care_bgl)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("care"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Renderer {
            device: device.clone(),
            queue: queue.clone(),
            care,
            canvas: [1.0, 1.0],
            outputs: Vec::new(),
            offscreen: None,
            hack_bgl,
            hack_layout,
            hack_bg,
            board_layout,
            board_buf,
            board_bg,
            feedback_bgl,
            feedback_hack_layout,
            step_bgl,
            step_layout,
            step_globals,
            step_stride,
            step_bg,
            step_pipes: HashMap::new(),
            particle_bgl,
            resolve_out_bgl,
            particle_step_layout,
            particle_resolve_layout,
            particle_pipes: HashMap::new(),
            resolve_pipes: HashMap::new(),
            particles: None,
            state_clamp_sampler,
            state_repeat_sampler,
            state: None,
            state_hack: None,
            state_front: 0,
            state_frame: 0,
            state_needs_clear: true,
            dim: 1.0,
            hack_pipes: HashMap::new(),
            line_pipes: HashMap::new(),
            mesh_global_bgl,
            mesh_layout,
            feedback_mesh_layout,
            board_mesh_layout,
            mesh_globals: None,
            mesh_pipes: HashMap::new(),
            mesh_buffers: HashMap::new(),
            depth: None,
            pic_bgl,
            pic_sampler,
            pic_uniform,
            deck: Deck::cards(),
            pic_ring: None,
            globals,
            limit,
            gain,
            limiter_bgl,
            limiter_measure,
            limiter_ease,
            limiter_sums,
            care_module,
            care_bgl,
            care_layout,
            care_pipes: HashMap::new(),
            sampler,
            slots: HashMap::new(),
            hue: 0.0,
            hue_on: true,
            antialias: true,
            aa_on: true,
        }
    }

    /// Set the canvas (logical pixels, the bounding box of every output) and
    /// the size the hack pass draws at. A size past what the GPU can draw is
    /// shrunk to fit in the same shape. A new canvas forgets the outputs
    /// ([`Renderer::set_outputs`]).
    pub fn resize(&mut self, canvas: [f32; 2], offscreen: [u32; 2]) {
        let offscreen = fit_texture(offscreen, self.device.limits().max_texture_dimension_2d);
        if self.canvas == canvas && self.offscreen.as_ref().is_some_and(|o| o.size == offscreen) {
            return;
        }
        if self.canvas != canvas {
            self.outputs.clear();
        }
        self.canvas = canvas;
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hack"),
            size: wgpu::Extent3d {
                width: offscreen[0],
                height: offscreen[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let limiter_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("limiter"),
            layout: &self.limiter_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry { binding: 1, resource: self.limit.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.gain.as_entire_binding() },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.limiter_sums.as_entire_binding(),
                },
            ],
        });
        self.offscreen = Some(Offscreen { view, size: offscreen, limiter_bg });
        self.slots.clear();
    }

    /// Tell the limiter where each output sits: x, y, width and height in
    /// the canvas's logical pixels, as in [`Placement::rect`]. It holds every
    /// one under `care.max_average` by itself, so a canvas with dark space
    /// between outputs, or one busy half, can't hide a bright output. With
    /// none (the default, and after the canvas changes) the whole canvas
    /// counts as one. Call it after [`Renderer::resize`].
    pub fn set_outputs(&mut self, rects: &[[f32; 4]]) {
        self.outputs = rects.iter().copied().filter(|r| r[2] > 0.0 && r[3] > 0.0).collect();
        // No desk has this many; keep the whole canvas limited if one does.
        if self.outputs.len() > MAX_OUTPUTS {
            self.outputs.clear();
        }
    }

    fn build_pipeline(
        &self,
        label: &str,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
        entry: &str,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    fn line_blend_state(blend: LineBlend) -> wgpu::BlendState {
        match blend {
            LineBlend::Alpha => wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            LineBlend::Add => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
            LineBlend::Max => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Max,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Max,
                },
            },
        }
    }

    fn build_line_pipeline(
        &self,
        label: &str,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
        blend: LineBlend,
    ) -> wgpu::RenderPipeline {
        self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_line"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                strip_index_format: None,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_line"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: OFFSCREEN_FORMAT,
                    blend: Some(Self::line_blend_state(blend)),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    fn ensure_state(&mut self, size: [u32; 2]) -> bool {
        let size = [size[0].max(1), size[1].max(1)];
        if self.state.as_ref().is_some_and(|s| s.size == size) {
            return false;
        }
        let make_tex = |label| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: STATE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            tex.create_view(&Default::default())
        };
        let views = [make_tex("state 0"), make_tex("state 1")];
        let make_bg = |view: &wgpu::TextureView, sampler: &wgpu::Sampler| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("feedback"),
                layout: &self.feedback_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        };
        let clamp_bgs = [
            make_bg(&views[0], &self.state_clamp_sampler),
            make_bg(&views[1], &self.state_clamp_sampler),
        ];
        let repeat_bgs = [
            make_bg(&views[0], &self.state_repeat_sampler),
            make_bg(&views[1], &self.state_repeat_sampler),
        ];
        let make_out_bg = |view: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("resolve_out"),
                layout: &self.resolve_out_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                }],
            })
        };
        let resolve_out_bgs = [make_out_bg(&views[0]), make_out_bg(&views[1])];
        self.state = Some(StateTextures { views, clamp_bgs, repeat_bgs, resolve_out_bgs, size });
        true
    }

    fn ensure_particles(&mut self, count: u32, state_size: [u32; 2]) -> bool {
        let count = count.max(1);
        let state_size = [state_size[0].max(1), state_size[1].max(1)];
        if self.particles.as_ref().is_some_and(|p| p.count == count && p.state_size == state_size) {
            return false;
        }
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let particles = buffer(&self.device, "particles", count as u64 * PARTICLE_BYTES, storage);
        let splat_bytes = state_size[0] as u64 * state_size[1] as u64 * 16;
        let splat = buffer(&self.device, "splat", splat_bytes, storage);
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particles"),
            layout: &self.particle_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: splat.as_entire_binding() },
            ],
        });
        self.particles = Some(ParticleBuffers { particles, splat, bg, count, state_size });
        true
    }

    fn build_compute_pipeline(
        &self,
        label: &str,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
        entry: &str,
    ) -> wgpu::ComputePipeline {
        self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    }

    fn build_mesh_pipeline(
        &self,
        label: &str,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
        cull: MeshCull,
    ) -> wgpu::RenderPipeline {
        let cull_mode = match cull {
            MeshCull::Back => Some(wgpu::Face::Back),
            MeshCull::None => None,
        };
        self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_mesh"),
                compilation_options: Default::default(),
                buffers: &[Some(MeshVertex::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_mesh"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: OFFSCREEN_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    fn ensure_depth(&mut self, size: [u32; 2]) {
        let size = [size[0].max(1), size[1].max(1)];
        if self.depth.as_ref().is_some_and(|d| d.size == size) {
            return;
        }
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mesh depth"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        self.depth = Some(DepthBuffer { view, size });
    }

    fn ensure_mesh_globals(&mut self, draws: usize) {
        let needed = draws.max(1);
        if self.mesh_globals.as_ref().is_some_and(|mg| mg.capacity >= needed) {
            return;
        }
        let capacity = needed.next_power_of_two();
        let globals_size = wgpu::BufferSize::new(size_of::<Globals>() as u64);
        let uni = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let buf = buffer(&self.device, "mesh_globals", (self.step_stride * capacity) as u64, uni);
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh_globals"),
            layout: &self.mesh_global_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: globals_size,
                }),
            }],
        });
        self.mesh_globals = Some(MeshGlobals { buf, bg, capacity });
    }

    fn new_ring(&self, slots: u32, edge: u32) -> PicRing {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pictures"),
            size: wgpu::Extent3d { width: edge, height: edge, depth_or_array_layers: slots },
            mip_level_count: edge.ilog2() + 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pictures"),
            layout: &self.pic_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.pic_sampler),
                },
                wgpu::BindGroupEntry { binding: 2, resource: self.pic_uniform.as_entire_binding() },
            ],
        });
        PicRing { hack: None, slots, edge, tex, bg, newest: -1, u: PicsU::zeroed() }
    }

    /// Hand a picture hack its pictures: start its turn over when it is new,
    /// bring the next picture in when one is due and the deck has it ready,
    /// and tell the shader where each one is.
    fn advance_pictures(&mut self, hack: &'static Hack, t: f32, off: [u32; 2]) {
        let Some(pc) = hack.pictures else {
            // Its turn is over: the next one starts with fresh pictures.
            if let Some(r) = self.pic_ring.as_mut() {
                r.hack = None;
            }
            return;
        };
        let slots = pc.slots.clamp(1, MAX_SLOTS);
        let fresh = self.pic_ring.as_ref().is_none_or(|r| {
            r.hack != Some(hack.id)
                || (r.newest >= 0 && t < r.u.slot[(r.newest % r.slots as i64) as usize][1])
        });
        if fresh {
            let edge = picture_edge(slots, off, self.device.limits().max_texture_dimension_2d);
            let mut ring = match self.pic_ring.take() {
                Some(r) if r.slots == slots && r.edge == edge => r,
                _ => self.new_ring(slots, edge),
            };
            ring.hack = Some(hack.id);
            ring.newest = -1;
            ring.u = PicsU::zeroed();
            self.pic_ring = Some(ring);
        }
        let ring = self.pic_ring.as_mut().expect("the ring is ready");
        loop {
            let due = ring.newest < 0
                || (pc.fill && ring.newest + 1 < slots as i64)
                || t >= ring.u.slot[(ring.newest % slots as i64) as usize][1] + pc.hold_secs;
            if !due {
                self.deck.want(ring.edge);
                break;
            }
            let Some(pic) = self.deck.take(ring.edge) else { break };
            ring.newest += 1;
            let slot = (ring.newest % slots as i64) as u32;
            upload_picture(&self.queue, &ring.tex, slot, &pic);
            ring.u.slot[slot as usize] = [pic.aspect, t, ring.newest as f32, 0.0];
        }
        ring.u.newest = ring.newest as f32;
        ring.u.hold = pc.hold_secs;
        ring.u.fade = pc.fade_secs;
        ring.u.slots = slots as f32;
        ring.u.edge = ring.edge as f32;
        ring.u.count = self.deck.count() as f32;
        self.queue.write_buffer(&self.pic_uniform, 0, bytemuck::bytes_of(&ring.u));
    }

    /// Whether `hack` has a picture to show, now or on its next frame. Asks
    /// the deck for one when it hasn't; always true without pictures.
    pub fn pictures_ready(&mut self, hack: &'static Hack) -> bool {
        let (Some(pc), Some(off)) = (hack.pictures, self.offscreen.as_ref()) else { return true };
        let slots = pc.slots.clamp(1, MAX_SLOTS);
        let ring = self.pic_ring.as_ref().filter(|r| r.hack == Some(hack.id));
        if ring.is_some_and(|r| r.newest >= 0) {
            return true;
        }
        let edge = ring.map_or_else(
            || picture_edge(slots, off.size, self.device.limits().max_texture_dimension_2d),
            |r| r.edge,
        );
        self.deck.has(edge)
    }

    /// Where the picture hacks get their pictures: the test cards until the
    /// saver hands over a folder.
    pub fn set_pictures(&mut self, deck: Deck) {
        self.deck = deck;
        if let Some(r) = self.pic_ring.as_mut() {
            r.hack = None;
        }
    }

    /// Compile a hack ahead of time. A shader error comes back as an error
    /// instead of taking the process down, and leaves the renderer able to
    /// show any other hack; `draw_canvas` fails the same way, before it
    /// records anything.
    pub fn prepare(&mut self, hack: &'static Hack) -> Result<()> {
        if self.hack_pipes.contains_key(hack.id) {
            return Ok(());
        }
        if hack.board && (hack.feedback.is_some() || hack.particles.is_some()) {
            return Err(anyhow!("hack {} cannot mix board with feedback or particles", hack.id));
        }
        if hack.particles.is_some() && hack.feedback.is_none() {
            return Err(anyhow!("hack {} uses particles without feedback", hack.id));
        }
        if let Some(pc) = hack.pictures {
            if hack.board || hack.particles.is_some() {
                return Err(anyhow!(
                    "hack {} cannot mix pictures with board or particles",
                    hack.id
                ));
            }
            if !(1..=MAX_SLOTS).contains(&pc.slots) {
                return Err(anyhow!(
                    "hack {} wants {} picture slots (1 to {MAX_SLOTS})",
                    hack.id,
                    pc.slots
                ));
            }
        }
        if let Some(lines) = hack.lines
            && lines.count == 0
        {
            return Err(anyhow!("hack {} has zero line instances", hack.id));
        }
        let prepared_mesh = if let Some(mesh_spec) = hack.mesh {
            if mesh_spec.draws.is_empty() {
                return Err(anyhow!("hack {} has no mesh draws", hack.id));
            }
            let mut vertices = Vec::new();
            let mut indices = Vec::new();
            let mut draws = Vec::with_capacity(mesh_spec.draws.len());
            for (di, d) in mesh_spec.draws.iter().enumerate() {
                if d.instances == 0 {
                    return Err(anyhow!("hack {} mesh draw {} has zero instances", hack.id, di));
                }
                let data = d.mesh.build();
                data.validate()?;
                let base_vertex = i32::try_from(vertices.len())
                    .map_err(|_| anyhow!("hack {} mesh vertex buffer overflow", hack.id))?;
                let first_index = u32::try_from(indices.len())
                    .map_err(|_| anyhow!("hack {} mesh index buffer overflow", hack.id))?;
                let index_count = u32::try_from(data.indices.len())
                    .map_err(|_| anyhow!("hack {} mesh index count overflow", hack.id))?;
                vertices.extend_from_slice(&data.vertices);
                indices.extend_from_slice(&data.indices);
                draws.push(MeshDrawRange {
                    first_index,
                    index_count,
                    base_vertex,
                    instances: d.instances,
                });
            }
            Some((mesh_spec.cull, vertices, indices, draws))
        } else {
            None
        };
        // An error outside a scope panics. A shader that does not validate,
        // a driver that can't build it and a GPU without room for its meshes
        // all come back as errors, so the caller can show another hack.
        let scopes = [
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Internal,
            wgpu::ErrorFilter::Validation,
        ]
        .map(|f| self.device.push_error_scope(f));
        let board = if hack.board {
            BOARD_BINDING.replace("CELLS", &crate::board::CELLS.to_string())
        } else {
            String::new()
        };
        let font =
            if hack.board || hack.text_heavy { crate::board::font_wgsl() } else { String::new() };
        // Text-heavy hacks get the text library: Layover's own lines, never
        // the board's cells unless they also ask for the board.
        let text = if hack.text_heavy {
            format!("{}\n{TEXT}", crate::text::text_wgsl())
        } else {
            String::new()
        };
        let raymarch = if hack.raymarch { RAYMARCH } else { "" };
        let feedback = if hack.feedback.is_some() { FEEDBACK } else { "" };
        let particles = if hack.particles.is_some() { PARTICLES } else { "" };
        let lines = if hack.lines.is_some() { LINES } else { "" };
        let mesh = if hack.mesh.is_some() { MESH } else { "" };
        // Pictures take the group after the feedback state when there is one.
        let pictures = if hack.pictures.is_some() {
            PICTURES.replace("PIC_GROUP", if hack.feedback.is_some() { "2" } else { "1" })
        } else {
            String::new()
        };
        let step_main = if hack.particles.is_some() {
            format!("{PARTICLE_MAIN}\n{RESOLVE_MAIN}")
        } else if hack.feedback.is_some() {
            STEP_MAIN.to_string()
        } else {
            String::new()
        };
        let line_main = if hack.lines.is_some() { LINE_MAIN } else { "" };
        let mesh_main = match hack.mesh {
            None => String::new(),
            Some(_) if hack.source.contains("fn mesh_surface(") => {
                format!("{MESH_MAIN}\n{MESH_SURFACE_FRAGMENT}")
            }
            Some(_) => format!("{MESH_MAIN}\n{MESH_FRAGMENT}"),
        };
        let source = format!(
            "{PRELUDE}\n{raymarch}\n{board}\n{font}\n{text}\n{feedback}\n{particles}\n{lines}\n{mesh}\n{pictures}\n{}\n{step_main}\n{HACK_MAIN}\n{line_main}\n{mesh_main}",
            hack.source
        );
        let module = self.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(hack.id),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        // A picture hack's layouts: its usual groups, then the pictures.
        let with_pictures = |groups: &[&wgpu::BindGroupLayout]| {
            let mut all: Vec<Option<&wgpu::BindGroupLayout>> =
                groups.iter().map(|g| Some(*g)).collect();
            all.push(Some(&self.pic_bgl));
            self.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("pictures"),
                bind_group_layouts: &all,
                immediate_size: 0,
            })
        };
        let pic_layouts = hack.pictures.map(|_| match hack.feedback {
            Some(_) => (
                with_pictures(&[&self.hack_bgl, &self.feedback_bgl]),
                with_pictures(&[&self.step_bgl, &self.feedback_bgl]),
                with_pictures(&[&self.mesh_global_bgl, &self.feedback_bgl]),
            ),
            None => (
                with_pictures(&[&self.hack_bgl]),
                with_pictures(&[&self.step_bgl]),
                with_pictures(&[&self.mesh_global_bgl]),
            ),
        });
        let step_layout = pic_layouts.as_ref().map_or(&self.step_layout, |l| &l.1);
        let (step_pipe, particle_pipe, resolve_pipe) = if hack.particles.is_some() {
            (
                None,
                Some(self.build_compute_pipeline(
                    hack.id,
                    &self.particle_step_layout,
                    &module,
                    "cs_particles",
                )),
                Some(self.build_compute_pipeline(
                    hack.id,
                    &self.particle_resolve_layout,
                    &module,
                    "cs_resolve",
                )),
            )
        } else {
            (
                hack.feedback.map(|_| {
                    self.build_pipeline(hack.id, step_layout, &module, "fs_step", STATE_FORMAT)
                }),
                None,
                None,
            )
        };
        let hack_layout = if let Some(l) = &pic_layouts {
            &l.0
        } else if hack.board {
            &self.board_layout
        } else if hack.feedback.is_some() {
            &self.feedback_hack_layout
        } else {
            &self.hack_layout
        };
        let pipe = self.build_pipeline(hack.id, hack_layout, &module, "fs_hack", OFFSCREEN_FORMAT);
        let line_pipe =
            hack.lines.map(|l| self.build_line_pipeline(hack.id, hack_layout, &module, l.blend));
        let mesh_layout = if let Some(l) = &pic_layouts {
            &l.2
        } else if hack.board {
            &self.board_mesh_layout
        } else if hack.feedback.is_some() {
            &self.feedback_mesh_layout
        } else {
            &self.mesh_layout
        };
        let mesh_res = prepared_mesh.map(|(cull, vertices, indices, draws)| {
            let v_bytes = bytemuck::cast_slice(&vertices);
            let i_bytes = bytemuck::cast_slice(&indices);
            let vertex = buffer(
                &self.device,
                "mesh vertices",
                v_bytes.len() as u64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            );
            let index = buffer(
                &self.device,
                "mesh indices",
                i_bytes.len() as u64,
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            );
            self.queue.write_buffer(&vertex, 0, v_bytes);
            self.queue.write_buffer(&index, 0, i_bytes);
            let mesh_pipe = self.build_mesh_pipeline(hack.id, mesh_layout, &module, cull);
            (mesh_pipe, MeshBuffers { vertex, index, draws })
        });
        // Innermost first; every scope is popped, whatever the others held.
        let errors: Vec<_> =
            scopes.into_iter().rev().map(|s| pollster::block_on(s.pop())).collect();
        if let Some(err) = errors.into_iter().flatten().next() {
            return Err(anyhow!("hack {} does not compile: {err}", hack.id));
        }
        if let Some(step_pipe) = step_pipe {
            self.step_pipes.insert(hack.id, step_pipe);
        }
        if let Some(particle_pipe) = particle_pipe {
            self.particle_pipes.insert(hack.id, particle_pipe);
        }
        if let Some(resolve_pipe) = resolve_pipe {
            self.resolve_pipes.insert(hack.id, resolve_pipe);
        }
        if let Some(line_pipe) = line_pipe {
            self.line_pipes.insert(hack.id, line_pipe);
        }
        if let Some((mesh_pipe, mesh_bufs)) = mesh_res {
            self.mesh_pipes.insert(hack.id, mesh_pipe);
            self.mesh_buffers.insert(hack.id, mesh_bufs);
        }
        self.hack_pipes.insert(hack.id, pipe);
        Ok(())
    }

    /// Draw the hack over the whole canvas and run the limiter. An error
    /// means this hack can't be drawn; the encoder is untouched and the next
    /// hack can have it.
    pub fn draw_canvas(&mut self, encoder: &mut wgpu::CommandEncoder, frame: &Frame) -> Result<()> {
        self.prepare(frame.hack)?;
        let off_size =
            self.offscreen.as_ref().ok_or_else(|| anyhow!("resize before drawing"))?.size;
        self.advance_pictures(frame.hack, frame.t, off_size);
        // A picture hack's pictures sit in the group after its others.
        let pic_group: u32 = if frame.hack.feedback.is_some() { 2 } else { 1 };

        if let Some(fb) = frame.hack.feedback {
            let state_size = match fb.max_height {
                Some(max_h) if off_size[1] > max_h => {
                    let h = max_h.max(1);
                    let w = ((h as f32) * (self.canvas[0] / self.canvas[1].max(1.0)))
                        .round()
                        .max(1.0) as u32;
                    fit_texture([w, h], self.device.limits().max_texture_dimension_2d)
                }
                _ => off_size,
            };
            let recreated = self.ensure_state(state_size);
            let particles_recreated =
                frame.hack.particles.is_some_and(|pt| self.ensure_particles(pt.count, state_size));
            if recreated || particles_recreated || self.state_hack != Some(frame.hack.id) {
                self.state_hack = Some(frame.hack.id);
                self.state_needs_clear = true;
                self.state_front = 0;
                self.state_frame = 0;
            }
            let state = self.state.as_ref().expect("state is ready");
            if self.state_needs_clear {
                {
                    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("state clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &state.views[0],
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                }
                if frame.hack.particles.is_some() {
                    let pbuf = self.particles.as_ref().expect("particles are ready");
                    encoder.clear_buffer(&pbuf.particles, 0, None);
                    encoder.clear_buffer(&pbuf.splat, 0, None);
                }
                self.state_needs_clear = false;
                self.state_front = 0;
                self.state_frame = 0;
            }

            let dt = frame.dt.max(1e-4);
            let max_steps = fb.max_steps.clamp(1, MAX_SUBSTEPS);
            let steps = (dt * fb.step_hz).round().clamp(1.0, max_steps as f32) as u32;
            let step_dt = dt / steps as f32;
            let fade = if fb.fade_secs > 0.0 { (-step_dt / fb.fade_secs).exp() } else { 1.0 };

            let mut buf = vec![0u8; steps as usize * self.step_stride];
            for i in 0..steps {
                let g = Globals {
                    canvas: self.canvas,
                    target_size: [state.size[0] as f32, state.size[1] as f32],
                    orbit: [0.0, 0.0],
                    time: frame.t + step_dt * i as f32,
                    seed: frame.seed,
                    dt: step_dt,
                    fade,
                    frame: (self.state_frame + i as u64) as f32,
                    line_count: 0.0,
                    mesh_draw: 0.0,
                    mesh_count: 0.0,
                    _pad: [0.0; 2],
                };
                let start = i as usize * self.step_stride;
                buf[start..start + size_of::<Globals>()].copy_from_slice(bytemuck::bytes_of(&g));
            }
            self.queue.write_buffer(&self.step_globals, 0, &buf);

            if let Some(pt) = frame.hack.particles {
                let pbuf = self.particles.as_ref().expect("particles are ready");
                let particle_pipe = &self.particle_pipes[frame.hack.id];
                let resolve_pipe = &self.resolve_pipes[frame.hack.id];
                let p_groups = pt.count.max(1).div_ceil(64);
                let r_groups = [state.size[0].div_ceil(8), state.size[1].div_ceil(8)];
                for i in 0..steps {
                    let src = self.state_front;
                    let dst = 1 - src;
                    let fb_bg =
                        if fb.wrap { &state.repeat_bgs[src] } else { &state.clamp_bgs[src] };
                    let dyn_off = i * self.step_stride as u32;
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("particles"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(particle_pipe);
                        pass.set_bind_group(0, &self.step_bg, &[dyn_off]);
                        pass.set_bind_group(1, fb_bg, &[]);
                        pass.set_bind_group(2, &pbuf.bg, &[]);
                        pass.dispatch_workgroups(p_groups, 1, 1);
                    }
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("resolve"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(resolve_pipe);
                        pass.set_bind_group(0, &self.step_bg, &[dyn_off]);
                        pass.set_bind_group(1, fb_bg, &[]);
                        pass.set_bind_group(2, &pbuf.bg, &[]);
                        pass.set_bind_group(3, &state.resolve_out_bgs[dst], &[]);
                        pass.dispatch_workgroups(r_groups[0], r_groups[1], 1);
                    }
                    self.state_front = dst;
                }
            } else {
                let step_pipe = &self.step_pipes[frame.hack.id];
                for i in 0..steps {
                    let src = self.state_front;
                    let dst = 1 - src;
                    let fb_bg =
                        if fb.wrap { &state.repeat_bgs[src] } else { &state.clamp_bgs[src] };
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("state step"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &state.views[dst],
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(step_pipe);
                    pass.set_bind_group(0, &self.step_bg, &[i * self.step_stride as u32]);
                    pass.set_bind_group(1, fb_bg, &[]);
                    if frame.hack.pictures.is_some()
                        && let Some(ring) = &self.pic_ring
                    {
                        pass.set_bind_group(2, &ring.bg, &[]);
                    }
                    pass.draw(0..3, 0..1);
                    self.state_front = dst;
                }
            }
            self.state_frame += steps as u64;
        } else {
            self.state_hack = None;
        }

        let orbit = self.care.orbit(frame.phase, self.canvas[1]);
        let globals = Globals {
            canvas: self.canvas,
            target_size: [off_size[0] as f32, off_size[1] as f32],
            orbit,
            time: frame.t,
            seed: frame.seed,
            dt: frame.dt.max(0.0),
            fade: 1.0,
            frame: self.state_frame as f32,
            line_count: frame.hack.lines.map_or(0.0, |l| l.count as f32),
            mesh_draw: 0.0,
            mesh_count: 0.0,
            _pad: [0.0; 2],
        };
        self.queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        self.hue = self.care.hue(frame.phase);
        self.hue_on = frame.hack.hue_turn;
        let whole = [[0.0, 0.0, self.canvas[0], self.canvas[1]]];
        let outputs: &[[f32; 4]] = if self.outputs.is_empty() { &whole } else { &self.outputs };
        let mut limit = Limit {
            drive: self.care.drive * self.dim,
            max_average: self.care.max_average,
            dt: frame.dt.max(0.0),
            hue: self.hue,
            hue_on: if self.hue_on { 1.0 } else { 0.0 },
            outputs: outputs.len() as f32,
            canvas: self.canvas,
            rects: [[0.0; 4]; MAX_OUTPUTS],
        };
        limit.rects[..outputs.len()].copy_from_slice(outputs);
        self.queue.write_buffer(&self.limit, 0, bytemuck::bytes_of(&limit));
        self.aa_on = self.antialias && !frame.hack.text_heavy;

        {
            let off = self.offscreen.as_ref().expect("offscreen is ready");
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hack"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &off.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.hack_pipes[frame.hack.id]);
            pass.set_bind_group(0, &self.hack_bg, &[]);
            if frame.hack.board {
                pass.set_bind_group(1, &self.board_bg, &[]);
            } else if let Some(fb) = frame.hack.feedback {
                let state = self.state.as_ref().expect("state is ready");
                let fb_bg = if fb.wrap {
                    &state.repeat_bgs[self.state_front]
                } else {
                    &state.clamp_bgs[self.state_front]
                };
                pass.set_bind_group(1, fb_bg, &[]);
            }
            if frame.hack.pictures.is_some()
                && let Some(ring) = &self.pic_ring
            {
                pass.set_bind_group(pic_group, &ring.bg, &[]);
            }
            pass.draw(0..3, 0..1);
            if frame.hack.mesh.is_none()
                && let Some(lines) = frame.hack.lines
                && lines.count > 0
            {
                pass.set_pipeline(&self.line_pipes[frame.hack.id]);
                pass.draw(0..4, 0..lines.count);
            }
        }
        if frame.hack.mesh.is_some() {
            let draw_count = self.mesh_buffers[frame.hack.id].draws.len();
            self.ensure_depth(off_size);
            self.ensure_mesh_globals(draw_count);
            let mb = &self.mesh_buffers[frame.hack.id];
            let mg = self.mesh_globals.as_ref().expect("mesh_globals is ready");
            let depth = self.depth.as_ref().expect("depth is ready");
            let mut mbuf = vec![0u8; draw_count * self.step_stride];
            for (d, dr) in mb.draws.iter().enumerate() {
                let dg =
                    Globals { mesh_draw: d as f32, mesh_count: dr.instances as f32, ..globals };
                let start = d * self.step_stride;
                mbuf[start..start + size_of::<Globals>()].copy_from_slice(bytemuck::bytes_of(&dg));
            }
            self.queue.write_buffer(&mg.buf, 0, &mbuf);

            let off = self.offscreen.as_ref().expect("offscreen is ready");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("mesh"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &off.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth.view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.mesh_pipes[frame.hack.id]);
                pass.set_vertex_buffer(0, mb.vertex.slice(..));
                pass.set_index_buffer(mb.index.slice(..), wgpu::IndexFormat::Uint32);
                if frame.hack.board {
                    pass.set_bind_group(1, &self.board_bg, &[]);
                } else if let Some(fb) = frame.hack.feedback {
                    let state = self.state.as_ref().expect("state is ready");
                    let fb_bg = if fb.wrap {
                        &state.repeat_bgs[self.state_front]
                    } else {
                        &state.clamp_bgs[self.state_front]
                    };
                    pass.set_bind_group(1, fb_bg, &[]);
                }
                if frame.hack.pictures.is_some()
                    && let Some(ring) = &self.pic_ring
                {
                    pass.set_bind_group(pic_group, &ring.bg, &[]);
                }
                for (d, dr) in mb.draws.iter().enumerate() {
                    let dyn_off = (d * self.step_stride) as u32;
                    pass.set_bind_group(0, &mg.bg, &[dyn_off]);
                    pass.draw_indexed(
                        dr.first_index..dr.first_index + dr.index_count,
                        dr.base_vertex,
                        0..dr.instances,
                    );
                }
            }
            if let Some(lines) = frame.hack.lines
                && lines.count > 0
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("lines"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &off.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.line_pipes[frame.hack.id]);
                pass.set_bind_group(0, &self.hack_bg, &[]);
                if frame.hack.board {
                    pass.set_bind_group(1, &self.board_bg, &[]);
                } else if let Some(fb) = frame.hack.feedback {
                    let state = self.state.as_ref().expect("state is ready");
                    let fb_bg = if fb.wrap {
                        &state.repeat_bgs[self.state_front]
                    } else {
                        &state.clamp_bgs[self.state_front]
                    };
                    pass.set_bind_group(1, fb_bg, &[]);
                }
                if frame.hack.pictures.is_some()
                    && let Some(ring) = &self.pic_ring
                {
                    pass.set_bind_group(pic_group, &ring.bg, &[]);
                }
                pass.draw(0..4, 0..lines.count);
            }
        }
        {
            let off = self.offscreen.as_ref().expect("offscreen is ready");
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("limiter"),
                timestamp_writes: None,
            });
            // `measure` samples once per 2 x 2 texels, 8 x 8 samples a group.
            pass.set_bind_group(0, &off.limiter_bg, &[]);
            pass.set_pipeline(&self.limiter_measure);
            pass.dispatch_workgroups(off.size[0].div_ceil(16), off.size[1].div_ceil(16), 1);
            pass.set_pipeline(&self.limiter_ease);
            pass.dispatch_workgroups(1, 1, 1);
        }
        Ok(())
    }

    /// Hand the Departure Board its cells.
    pub fn set_board(&self, data: &BoardData) {
        self.queue.write_buffer(&self.board_buf, 0, bytemuck::bytes_of(data));
    }

    /// Dim every frame by `dim` (cheap mode), 1 for full drive.
    pub fn set_dim(&mut self, dim: f32) {
        self.dim = dim.clamp(0.1, 1.0);
    }

    /// Smooth stair-steps in the care pass (skipped on text-heavy hacks).
    pub fn set_antialias(&mut self, on: bool) {
        self.antialias = on;
    }

    /// Forget the limiter's gain, for a new run.
    pub fn reset_limiter(&self) {
        self.queue.write_buffer(&self.gain, 0, bytemuck::bytes_of(&[0.0f32, 0.0f32]));
    }

    /// Forget ping-pong feedback state, for a new run.
    pub fn reset_state(&mut self) {
        if let Some(r) = self.pic_ring.as_mut() {
            r.hack = None;
        }
        self.state_hack = None;
        self.state_front = 0;
        self.state_frame = 0;
        self.state_needs_clear = true;
    }

    fn care_pipe(&mut self, format: wgpu::TextureFormat) -> &wgpu::RenderPipeline {
        if !self.care_pipes.contains_key(&format) {
            let pipe =
                self.build_pipeline("care", &self.care_layout, &self.care_module, "fs", format);
            self.care_pipes.insert(format, pipe);
        }
        &self.care_pipes[&format]
    }

    /// Draw one output's part of the canvas through the care pass. `slot`
    /// identifies the output so each keeps its own uniforms.
    pub fn draw_output(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        place: &Placement,
        fade: f32,
    ) -> Result<()> {
        self.care_pipe(format);
        let off = self.offscreen.as_ref().ok_or_else(|| anyhow!("resize before drawing"))?;
        if !self.slots.contains_key(&slot) {
            let uniform = buffer(
                &self.device,
                "care",
                size_of::<CareU>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("care"),
                layout: &self.care_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&off.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry { binding: 2, resource: uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: self.gain.as_entire_binding() },
                ],
            });
            self.slots.insert(slot, Slot { uniform, bind });
        }
        let u = CareU {
            rect: place.rect,
            canvas: self.canvas,
            px_to_canvas: [
                place.rect[2] / place.px[0].max(1) as f32,
                place.rect[3] / place.px[1].max(1) as f32,
            ],
            drive: self.care.drive * self.dim,
            white: self.care.white,
            hue: self.hue,
            hue_on: if self.hue_on { 1.0 } else { 0.0 },
            fade: fade.clamp(0.0, 1.0),
            aa_on: if self.aa_on { 1.0 } else { 0.0 },
            _pad: [0.0; 2],
        };
        let s = &self.slots[&slot];
        self.queue.write_buffer(&s.uniform, 0, bytemuck::bytes_of(&u));
        let pipe = &self.care_pipes[&format];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("care"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &s.bind, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }
}

/// Write every mip level of `pic` into layer `slot`.
fn upload_picture(queue: &wgpu::Queue, tex: &wgpu::Texture, slot: u32, pic: &Picture) {
    for (level, data) in pic.levels.iter().enumerate().take(tex.mip_level_count() as usize) {
        let e = (pic.edge >> level).max(1);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: level as u32,
                origin: wgpu::Origin3d { x: 0, y: 0, z: slot },
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * e),
                rows_per_image: Some(e),
            },
            wgpu::Extent3d { width: e, height: e, depth_or_array_layers: 1 },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{fit_texture, picture_edge};

    #[test]
    fn a_canvas_past_the_gpu_limit_shrinks_in_the_same_shape() {
        assert_eq!(fit_texture([9120, 2160], 8192), [8192, 1940]);
        assert_eq!(fit_texture([2160, 9120], 8192), [1940, 8192]);
        assert_eq!(fit_texture([2560, 720], 8192), [2560, 720]);
        assert_eq!(fit_texture([0, 0], 8192), [1, 1]);
        assert_eq!(fit_texture([100_000, 4], 8192), [8192, 1]);
    }

    #[test]
    fn picture_layers_follow_the_canvas_and_shrink_for_many_slots() {
        assert_eq!(picture_edge(2, [256, 72], 8192), 256);
        assert_eq!(picture_edge(2, [5120, 1440], 8192), 2048);
        assert_eq!(picture_edge(8, [2560, 1440], 8192), 1024);
        assert_eq!(picture_edge(16, [2560, 1440], 8192), 512);
        assert_eq!(picture_edge(1, [5120, 1440], 1024), 1024);
    }
}
