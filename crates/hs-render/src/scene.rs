//! Escena 3D sobre wgpu, dibujada en una textura fuera de pantalla.
//!
//! La interfaz registra la textura en egui y la muestra como imagen, de modo
//! que el renderer no depende de ella. Los colores se escriben tal como se ven
//! (sRGB sin conversión), igual que en la vista 2D.

use crate::colormap::{HYPSOMETRIC, WATER};
use crate::grid::{GridLayer, GridView, PARTICLES, State};
use crate::tiles::{self, Terrain, Tile, View, visible};
use crate::{LocalFrame, OrbitCamera, TerrainMesh};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use hs_core::{HsError, HsResult};
use std::ops::Range;
use wgpu::util::DeviceExt;

pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;
/// Celdas por lado de cada bloque (igual que en `scene.wgsl`).
const CHUNK: u32 = 128;
/// Subpasos de partícula por cuadro, como máximo.
const MAX_SUBSTEPS: f32 = 64.0;
/// Superficie de pantalla por partícula dibujada.
const PIXELS_PER_PARTICLE: f32 = 150.0;
/// Vida de una partícula (segundos reales).
const PARTICLE_LIFE: f32 = 3.0;
/// Gotas dibujadas con la lluvia en su máximo.
const DROPS: f32 = 24_000.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    light: [f32; 4],
    view: [f32; 4],
    grid: [f32; 4],
    cells: [u32; 4],
    water: [f32; 4],
    motion: [f32; 4],
    fx: [f32; 4],
    rain_box: [f32; 4],
    water_stops: [[f32; 4]; WATER.len()],
    ground_stops: [[f32; 4]; HYPSOMETRIC.len()],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaterColor {
    /// Aspecto de agua en movimiento: es un efecto visual, sin escala.
    Real,
    Depth,
    Speed,
}

/// Opciones de visualización (no afectan el modelo).
#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub vertical_exaggeration: f32,
    /// Equidistancia de curvas de nivel [m]; 0 = sin curvas.
    pub contour_interval: f32,
    pub background: [f64; 3],
    /// Fondo del modelo en lugar del terreno, donde hay malla.
    pub bed: bool,
    pub water: bool,
    pub water_color: WaterColor,
    /// Tope de la escala de color (m o m/s).
    pub water_top: f32,
    /// Tirante desde el que se dibuja agua (m).
    pub min_depth: f32,
    pub opacity: f32,
    /// Posición entre los dos instantes cargados, de 0 a 1.
    pub blend: f32,
    pub vectors: bool,
    pub particles: bool,
    /// Velocidad a la que vectores y trazas alcanzan su largo máximo (m/s).
    pub speed_top: f32,
    pub buildings: bool,
    pub lines: bool,
    pub network: bool,
    /// Lluvia visual, de 0 (no llueve) a 1 (pico de la tormenta).
    pub rain: f32,
    /// Reloj de las animaciones del agua y la lluvia (segundos reales).
    pub clock: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            vertical_exaggeration: 1.0,
            contour_interval: 0.0,
            background: [0.11, 0.12, 0.13],
            bed: true,
            water: true,
            water_color: WaterColor::Depth,
            water_top: 1.0,
            min_depth: 0.01,
            opacity: 0.9,
            blend: 0.0,
            vectors: false,
            particles: false,
            speed_top: 1.0,
            buildings: true,
            lines: true,
            network: true,
            rain: 0.0,
            clock: 0.0,
        }
    }
}

/// Tubo entre dos puntos locales, o línea si se carga como tal.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Rod {
    pub a: [f32; 3],
    pub radius: f32,
    pub b: [f32; 3],
    /// Radio mínimo en pantalla (píxeles).
    pub min_px: f32,
    pub color: [f32; 4],
}

/// Vértice de un sólido.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
}

/// Geometría que acompaña al terreno.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    /// Líneas apoyadas en el terreno.
    Lines,
    /// Red enterrada: se ve a través del terreno.
    Network,
}

struct Buffer {
    data: wgpu::Buffer,
    count: u32,
}

impl Buffer {
    fn new<T: Pod>(device: &wgpu::Device, items: &[T], usage: wgpu::BufferUsages) -> Option<Self> {
        (!items.is_empty()).then(|| Self {
            data: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(items),
                usage,
            }),
            count: items.len() as u32,
        })
    }
}

struct Target {
    size: (u32, u32),
    color: wgpu::Texture,
    view: wgpu::TextureView,
    samples: wgpu::TextureView,
    depth: wgpu::TextureView,
}

struct Pipelines {
    terrain: wgpu::RenderPipeline,
    bed: wgpu::RenderPipeline,
    water: wgpu::RenderPipeline,
    vectors: wgpu::RenderPipeline,
    particles: wgpu::RenderPipeline,
    rods: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    solids: wgpu::RenderPipeline,
    rain: wgpu::RenderPipeline,
    veil: wgpu::RenderPipeline,
    /// `None` si el dispositivo no admite cómputo.
    step: Option<wgpu::ComputePipeline>,
}

pub struct Scene {
    layouts: [wgpu::BindGroupLayout; 2],
    globals: wgpu::Buffer,
    pipelines: Pipelines,
    terrain_layout: wgpu::BindGroupLayout,
    terrain: Option<Terrain>,
    tile: Buffer,
    grid: GridLayer,
    /// La malla es la de una corrida y no la vacía.
    has_grid: bool,
    chunk: Buffer,
    solids: Option<Buffer>,
    lines: Option<Buffer>,
    network: Option<Buffer>,
    target: Option<Target>,
}

fn layouts(device: &wgpu::Device, compute: bool) -> [wgpu::BindGroupLayout; 2] {
    use wgpu::ShaderStages as S;
    let all = if compute {
        S::VERTEX_FRAGMENT | S::COMPUTE
    } else {
        S::VERTEX_FRAGMENT
    };
    let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    let texture = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: false },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let buffer = |ty| wgpu::BindingType::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let make = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries,
        })
    };
    [
        make(
            "scene",
            &[
                entry(0, all, buffer(wgpu::BufferBindingType::Uniform)),
                entry(1, all, texture),
                entry(2, all, texture),
                entry(3, all, texture),
            ],
        ),
        make(
            "particles",
            &[entry(
                0,
                S::COMPUTE,
                buffer(wgpu::BufferBindingType::Storage { read_only: false }),
            )],
        ),
    ]
}

fn pipelines(
    device: &wgpu::Device,
    groups: &[wgpu::BindGroupLayout; 2],
    ground: &wgpu::BindGroupLayout,
    compute: bool,
) -> Pipelines {
    let shader = device.create_shader_module(wgpu::include_wgsl!("scene.wgsl"));
    let layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: groups,
            ..Default::default()
        })
    };
    let scene = layout("scene", &[Some(&groups[0])]);
    let terrain = layout("terrain", &[Some(&groups[0]), Some(ground)]);
    let rod = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32, 4 => Float32x4];
    let tile = wgpu::vertex_attr_array![0 => Uint32x2, 1 => Uint32, 2 => Uint32];
    let solid = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
    let particle = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x2];
    let make = |vs: &str,
                fs: &str,
                buffer: Option<(usize, wgpu::VertexStepMode, &[wgpu::VertexAttribute])>,
                write: bool| {
        let buffers: Vec<_> = buffer
            .map(|(stride, step_mode, attributes)| {
                Some(wgpu::VertexBufferLayout {
                    array_stride: stride as u64,
                    step_mode,
                    attributes,
                })
            })
            .into_iter()
            .collect();
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(vs),
            layout: Some(if vs == "terrain_vs" { &terrain } else { &scene }),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(vs),
                buffers: &buffers,
                compilation_options: Default::default(),
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: SAMPLES,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fs),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    use wgpu::VertexStepMode::{Instance, Vertex as PerVertex};
    let rods = Some((size_of::<Rod>(), Instance, &rod[..]));
    Pipelines {
        terrain: make(
            "terrain_vs",
            "terrain_fs",
            Some((size_of::<Tile>(), Instance, &tile)),
            true,
        ),
        bed: make("bed_vs", "bed_fs", None, true),
        water: make("water_vs", "water_fs", None, true),
        vectors: make("vector_vs", "flat_fs", None, false),
        particles: make(
            "particle_vs",
            "flat_fs",
            Some((32, Instance, &particle)),
            false,
        ),
        rods: make("rod_vs", "rod_fs", rods, true),
        lines: make("line_vs", "flat_fs", rods, true),
        solids: make(
            "solid_vs",
            "solid_fs",
            Some((size_of::<Vertex>(), PerVertex, &solid)),
            true,
        ),
        rain: make("rain_vs", "flat_fs", None, false),
        veil: make("veil_vs", "flat_fs", None, false),
        step: compute.then(|| {
            let layout = layout("particles", &[Some(&groups[0]), Some(&groups[1])]);
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("particles"),
                layout: Some(&layout),
                module: &shader,
                entry_point: Some("particle_cs"),
                compilation_options: Default::default(),
                cache: None,
            })
        }),
    }
}

/// Gotas para una intensidad de 0 a 1. Una llovizna también se ve.
fn drops(rain: f32) -> u32 {
    (DROPS * (0.03 + 0.97 * rain.powf(1.3))) as u32
}

/// Índices de un bloque. Cada triángulo empieza en la esquina noroeste de su
/// celda, que es el vértice que fija los valores planos.
fn chunk_indices() -> Vec<u16> {
    let side = CHUNK + 1;
    (0..CHUNK * CHUNK)
        .flat_map(|k| {
            let a = k / CHUNK * side + k % CHUNK;
            [a, a + side, a + side + 1, a, a + side + 1, a + 1]
        })
        .map(|i| i as u16)
        .collect()
}

impl Scene {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let compute = device.limits().max_compute_invocations_per_workgroup >= 64;
        let layouts = layouts(device, compute);
        let terrain_layout = tiles::layout(device);
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipelines: pipelines(device, &layouts, &terrain_layout, compute),
            terrain_layout,
            terrain: None,
            tile: Buffer::new(device, &tiles::indices(), wgpu::BufferUsages::INDEX)
                .expect("mosaico con índices"),
            grid: GridLayer::empty(device, queue, &globals, [&layouts[0], &layouts[1]]),
            has_grid: false,
            chunk: Buffer::new(device, &chunk_indices(), wgpu::BufferUsages::INDEX)
                .expect("bloque con índices"),
            solids: None,
            lines: None,
            network: None,
            target: None,
            layouts,
            globals,
        }
    }

    /// Puntos por lado que admite la placa en una textura.
    pub fn max_side(device: &wgpu::Device) -> usize {
        device.limits().max_texture_dimension_2d as usize
    }

    pub fn set_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &TerrainMesh,
    ) -> HsResult<()> {
        let max = Self::max_side(device);
        if mesh.size[0].max(mesh.size[1]) > max {
            return Err(HsError::InvalidInput(format!(
                "el terreno supera los {max} puntos por lado que admite la placa"
            )));
        }
        self.terrain = Some(Terrain::new(device, queue, &self.terrain_layout, mesh));
        Ok(())
    }

    /// Malla de la corrida que se muestra; `None` la quita.
    pub fn set_grid(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: Option<&GridView>,
        frame: LocalFrame,
    ) -> HsResult<()> {
        let layouts = [&self.layouts[0], &self.layouts[1]];
        self.has_grid = false;
        self.grid = match grid {
            None => GridLayer::empty(device, queue, &self.globals, layouts),
            Some(g) => {
                let l = GridLayer::new(device, queue, &self.globals, layouts, g, frame)?;
                self.has_grid = true;
                l
            }
        };
        Ok(())
    }

    pub fn has_grid(&self) -> bool {
        self.has_grid
    }

    /// Instantes entre los que se dibuja (`Style::blend`). Para uno solo, los
    /// dos iguales.
    pub fn set_states(&mut self, queue: &wgpu::Queue, a: State, b: State) -> HsResult<()> {
        self.grid.show(queue, a, b)
    }

    pub fn set_rods(&mut self, device: &wgpu::Device, which: Overlay, rods: &[Rod]) {
        let b = Buffer::new(device, rods, wgpu::BufferUsages::VERTEX);
        match which {
            Overlay::Lines => self.lines = b,
            Overlay::Network => self.network = b,
        }
    }

    /// Triángulos de los edificios.
    pub fn set_solids(&mut self, device: &wgpu::Device, v: &[Vertex]) {
        self.solids = Buffer::new(device, v, wgpu::BufferUsages::VERTEX);
    }

    /// Reparte de nuevo las partículas; hace falta al saltar en el tiempo.
    pub fn restart_particles(&self, queue: &wgpu::Queue) {
        self.grid.restart_particles(queue);
    }

    pub fn particles_supported(&self) -> bool {
        self.pipelines.step.is_some()
    }

    /// Buffer de partículas, para pruebas.
    pub fn particle_buffer(&self) -> &wgpu::Buffer {
        &self.grid.particles
    }

    /// Dibuja y devuelve la textura de color y si es nueva. `elapsed` son los
    /// segundos simulados y reales desde el cuadro anterior; en pausa, cero.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        camera: &OrbitCamera,
        style: &Style,
        elapsed: [f32; 2],
    ) -> (&wgpu::TextureView, bool) {
        let size = (size.0.max(1), size.1.max(1));
        let recreated = self.target.as_ref().is_none_or(|t| t.size != size);
        if recreated {
            self.target = Some(Target::new(device, size));
        }
        let water = self.has_grid && style.water && self.grid.has_state();
        let vectors = water && style.vectors;
        let particles = water && style.particles;
        let stride = self.vector_stride(camera, size.1);
        let globals = self.globals_for(size, camera, style, elapsed, stride);
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let ex = style.vertical_exaggeration.max(0.01);
        let [x, y, up, pixel] = globals.eye;
        let view = |z: [f32; 2]| View {
            eye: Vec3::new(x, y, up),
            view_proj: glam::Mat4::from_cols_array_2d(&globals.view_proj),
            pixel,
            z: z.map(|z| z * ex),
        };
        let tiles = self
            .terrain
            .as_mut()
            .map(|t| t.prepare(device, queue, &view([0.0, t.z_range])));
        let chunks = self.visible_chunks(&view(self.grid.z_range()));

        let mut enc = device.create_command_encoder(&Default::default());
        let group = self.grid.group();
        if let Some(step) = self.pipelines.step.as_ref().filter(|_| particles) {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(step);
            pass.set_bind_group(0, group, &[]);
            pass.set_bind_group(1, &self.grid.particle_group, &[]);
            pass.dispatch_workgroups(PARTICLES.div_ceil(64), 1, 1);
        }
        let target = self.target.as_ref().expect("creado arriba");
        let p = &self.pipelines;
        {
            let [r, g, b] = style.background;
            let clear = wgpu::Color { r, g, b, a: 1.0 };
            let mut pass = target.pass(&mut enc, wgpu::LoadOp::Clear(clear));
            pass.set_bind_group(0, group, &[]);
            if let Some((t, n)) = self.terrain.as_ref().zip(tiles) {
                pass.set_pipeline(&p.terrain);
                pass.set_bind_group(1, &t.group, &[]);
                pass.set_vertex_buffer(0, t.tiles.slice(..));
                pass.set_index_buffer(self.tile.data.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..self.tile.count, 0, 0..n);
            }
            if let Some(b) = self.solids.as_ref().filter(|_| style.buildings) {
                pass.set_pipeline(&p.solids);
                pass.set_vertex_buffer(0, b.data.slice(..));
                pass.draw(0..b.count, 0..1);
            }
            pass.set_index_buffer(self.chunk.data.slice(..), wgpu::IndexFormat::Uint16);
            if self.has_grid && style.bed {
                pass.set_pipeline(&p.bed);
                for k in &chunks {
                    pass.draw_indexed(0..self.chunk.count, 0, k.clone());
                }
            }
            if water {
                pass.set_pipeline(&p.water);
                for k in &chunks {
                    pass.draw_indexed(0..self.chunk.count, 0, k.clone());
                }
            }
            if let Some(b) = self.lines.as_ref().filter(|_| style.lines) {
                pass.set_pipeline(&p.lines);
                pass.set_vertex_buffer(0, b.data.slice(..));
                pass.draw(0..6, 0..b.count);
            }
            if vectors {
                pass.set_pipeline(&p.vectors);
                let n = self.grid.nx.div_ceil(stride) * self.grid.ny.div_ceil(stride);
                pass.draw(0..9, 0..n);
            }
            if particles {
                pass.set_pipeline(&p.particles);
                pass.set_vertex_buffer(0, self.grid.particles.slice(..));
                pass.draw(0..6, 0..self.visible_particles(camera, size.1));
            }
            let rain = style.rain.clamp(0.0, 1.0);
            if rain > 0.0 {
                // El velo cambiaría los colores que se leen contra la escala.
                if style.water_color == WaterColor::Real {
                    pass.set_pipeline(&p.veil);
                    pass.draw(0..3, 0..1);
                }
                pass.set_pipeline(&p.rain);
                pass.draw(0..6, 0..drops(rain));
            }
        }
        // Con la profundidad en cero, la red se ve a través del terreno.
        if let Some(b) = self.network.as_ref().filter(|_| style.network) {
            let mut pass = target.pass(&mut enc, wgpu::LoadOp::Load);
            pass.set_bind_group(0, group, &[]);
            pass.set_pipeline(&p.rods);
            pass.set_vertex_buffer(0, b.data.slice(..));
            pass.draw(0..144, 0..b.count);
        }
        queue.submit([enc.finish()]);
        (&target.view, recreated)
    }

    /// Bloques de la malla que pueden verse, en tramos corridos.
    fn visible_chunks(&self, v: &View) -> Vec<Range<u32>> {
        let g = &self.grid;
        let cols = g.nx.div_ceil(CHUNK);
        let mut out: Vec<Range<u32>> = Vec::new();
        for k in 0..cols * g.ny.div_ceil(CHUNK) {
            let (i, j) = (k % cols * CHUNK, k / cols * CHUNK);
            let x = [i, (i + CHUNK).min(g.nx)].map(|i| g.corner[0] + i as f32 * g.dx);
            let y = [(j + CHUNK).min(g.ny), j].map(|j| g.corner[1] - j as f32 * g.dx);
            let lo = Vec3::new(x[0], y[0], v.z[0]);
            if !visible(&v.view_proj, lo, Vec3::new(x[1], y[1], v.z[1])) {
                continue;
            }
            match out.last_mut() {
                Some(r) if r.end == k => r.end += 1,
                _ => out.push(k..k + 1),
            }
        }
        out
    }

    /// Celdas entre flechas para que queden a unos 26 píxeles.
    fn vector_stride(&self, camera: &OrbitCamera, height: u32) -> u32 {
        let px = camera.distance * camera.pixel_size(height);
        let n = (26.0 * px / self.grid.dx).ceil();
        (n as u32).clamp(1, self.grid.nx.max(self.grid.ny))
    }

    /// Partículas que se dibujan: de lejos, menos, para no tapar el agua.
    fn visible_particles(&self, camera: &OrbitCamera, height: u32) -> u32 {
        let px = camera.distance * camera.pixel_size(height);
        let side = self.grid.dx / px;
        let area = (self.grid.nx as f32 * side) * (self.grid.ny as f32 * side);
        ((area * camera.pitch.sin() / PIXELS_PER_PARTICLE) as u32).clamp(64, PARTICLES)
    }

    fn globals_for(
        &self,
        (w, h): (u32, u32),
        camera: &OrbitCamera,
        s: &Style,
        [simulated, real]: [f32; 2],
        stride: u32,
    ) -> Globals {
        let ex = s.vertical_exaggeration.max(0.01);
        let mut cam = *camera;
        cam.target.z *= ex;
        let eye = cam.eye();
        let light = Vec3::new(-0.5, 0.6, 0.8).normalize();
        let g = &self.grid;
        let top = s.speed_top.max(0.01);
        // Medio lado de celda por subpaso, salvo a velocidades extremas.
        let substeps = (simulated * top / g.dx / 0.5)
            .ceil()
            .clamp(1.0, MAX_SUBSTEPS);
        let stop = |c: [f32; 3]| [c[0], c[1], c[2], 1.0];
        let flags = u32::from(self.has_grid && s.bed)
            | u32::from(s.water_color == WaterColor::Speed) << 1
            | u32::from(s.water_color == WaterColor::Real) << 2;
        // La caja de lluvia va de la cámara a lo que se mira.
        let side = 1.3 * cam.distance;
        let middle = eye.lerp(cam.target, 0.5);
        Globals {
            view_proj: cam
                .view_proj_reversed(w as f32 / h as f32)
                .to_cols_array_2d(),
            eye: [eye.x, eye.y, eye.z, cam.pixel_size(h)],
            light: [light.x, light.y, light.z, 0.0],
            view: [
                ex,
                self.terrain.as_ref().map_or(1.0, |t| t.z_range),
                s.contour_interval.max(0.0),
                PARTICLE_LIFE,
            ],
            grid: [g.corner[0], g.corner[1], g.dx, top],
            cells: [g.nx, g.ny, stride, flags],
            // Nunca se dibuja una celda seca, cualquiera sea el umbral.
            water: [
                s.min_depth.max(1e-6),
                s.water_top,
                s.opacity.clamp(0.0, 1.0),
                s.blend.clamp(0.0, 1.0),
            ],
            motion: [simulated / substeps, real, substeps, 0.0],
            fx: [s.clock, s.rain.clamp(0.0, 1.0), side, 0.0],
            rain_box: [middle.x, middle.y, middle.z, 0.0],
            water_stops: WATER.map(|(_, c)| stop(c)),
            ground_stops: HYPSOMETRIC.map(|(_, c)| stop(c)),
        }
    }

    /// Última imagen dibujada, RGBA sin relleno entre filas. Espera a la placa.
    pub fn read_pixels(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> HsResult<([u32; 2], Vec<u8>)> {
        let fail = |e: &dyn std::fmt::Display| HsError::Engine(format!("lectura de imagen: {e}"));
        let t = self
            .target
            .as_ref()
            .ok_or_else(|| fail(&"no hay nada dibujado"))?;
        let (w, h) = t.size;
        // wgpu exige filas múltiplo de 256 bytes.
        let row = (4 * w).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene readback"),
            size: row as u64 * h as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            t.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            t.color.size(),
        );
        queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| drop(tx.send(r)));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| fail(&e))?;
        rx.recv().map_err(|e| fail(&e))?.map_err(|e| fail(&e))?;
        let data = buffer.slice(..).get_mapped_range().map_err(|e| fail(&e))?;
        let mut out = Vec::with_capacity(4 * w as usize * h as usize);
        for r in data.chunks_exact(row as usize) {
            out.extend_from_slice(&r[..4 * w as usize]);
        }
        Ok(([w, h], out))
    }
}

impl Target {
    fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
        let make = |format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("scene target"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        };
        let none = wgpu::TextureUsages::empty();
        let color = make(
            COLOR_FORMAT,
            1,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        );
        Self {
            size,
            view: color.create_view(&Default::default()),
            samples: make(COLOR_FORMAT, SAMPLES, none).create_view(&Default::default()),
            depth: make(DEPTH_FORMAT, SAMPLES, none).create_view(&Default::default()),
            color,
        }
    }

    fn pass<'a>(
        &self,
        enc: &'a mut wgpu::CommandEncoder,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPass<'a> {
        enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.samples,
                depth_slice: None,
                resolve_target: Some(&self.view),
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        })
    }
}
