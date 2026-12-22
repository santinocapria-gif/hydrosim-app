//! `hs-gpu`: los pasos hidráulicos de `hs-surface` en la placa de video
//! (ADR-008).
//!
//! Es el mismo esquema de segundo orden, en f32. Para no perder volumen por
//! redondeo, el agua se cuenta en unidades enteras (ver `step.wgsl`). La lluvia,
//! la infiltración, la red y el balance siguen en el solver de CPU.

mod measure;

pub use measure::{MIN_GAIN, Measure, TEST_SIDES, measure};

use bytemuck::{Pod, Zeroable, cast_slice};
use hs_core::{HsError, HsResult};
use hs_surface::accel::*;
use hs_surface::{Boundary, Equations, Order, Solver};
use std::collections::BTreeMap;
use std::time::Instant;
use wgpu::BufferUsages as Use;
use wgpu::util::DeviceExt;

/// Duración buscada de cada envío a la placa (s). Windows corta los que pasan
/// de 2 s.
const SUBMIT: f64 = 0.1;
/// Pasos por envío, como máximo.
const MAX_BATCH: usize = 256;
/// Celdas por grupo de trabajo en x y en y (`@workgroup_size` del shader).
const GROUP: [usize; 2] = [64, 4];

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Params {
    nx: u32,
    ny: u32,
    edges: u32,
    bounds: u32,
    dx: f32,
    h_dry: f32,
    courant: f32,
    dt_max: f32,
    source_dt: f32,
    watched: u32,
    ordered: u32,
    spare: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Clock {
    start: f32,
    length: f32,
    elapsed: f32,
    dt: f32,
    dt_min: f32,
    middle: f32,
    edge_first: f32,
    edge_last: f32,
    above: f32,
    steps: u32,
    status: u32,
    clipped: u32,
    drained: u32,
    speed: u32,
    froude: u32,
    deepest: u32,
    pause: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Edge {
    cell: u32,
    side: u32,
    bound: u32,
    node: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Bound {
    kind: u32,
    first: u32,
    count: u32,
    curve: u32,
    curve_count: u32,
    whole: i32,
    part: u32,
    rise: f32,
    q0: f32,
    q1: f32,
    slope: f32,
    share: f32,
}

fn engine(e: impl std::fmt::Display) -> HsError {
    HsError::Engine(format!("placa de video: {e}"))
}

/// Cota en metros enteros y fracción de 2⁻²⁴ m.
fn split(z: f64) -> (i32, u32) {
    let units = (z / UNIT).round() as i64;
    ((units >> 24) as i32, (units & 0xff_ffff) as u32)
}

/// Un dispositivo de cálculo.
pub struct Device {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    software: bool,
}

impl Device {
    /// La placa de más rendimiento.
    pub fn open() -> HsResult<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            // Sin la comprobación de despachos indirectos: agrega una pasada
            // por cada uno, y los tamaños los escribe este mismo módulo.
            flags: wgpu::InstanceFlags::empty(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| engine(format!("no hay ninguna disponible ({e})")))?;
        let info = adapter.get_info();
        let has = adapter.limits();
        let limits = wgpu::Limits {
            max_buffer_size: has.max_buffer_size,
            max_storage_buffer_binding_size: has.max_storage_buffer_binding_size,
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("hydrosim"),
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(engine)?;
        // El error de cada operación se lee al esperar el resultado.
        device.on_uncaptured_error(std::sync::Arc::new(|e| {
            tracing::error!("placa de video: {e}");
        }));
        Ok(Self {
            device,
            queue,
            name: format!("{} ({})", info.name, info.backend),
            software: info.device_type == wgpu::DeviceType::Cpu,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Es un emulador por software: sirve para probar, no acelera nada.
    pub fn is_software(&self) -> bool {
        self.software
    }

    /// Prepara el cálculo de una malla.
    pub fn solver(self, s: &Setup) -> HsResult<Gpu> {
        Gpu::new(self, s)
    }

    /// Pasa los pasos hidráulicos de `s` a este dispositivo, aunque sea un
    /// emulador.
    pub fn accelerate(self, s: &mut Solver) -> HsResult<()> {
        s.accelerate(|setup| Ok(Box::new(self.solver(setup)?)))
    }
}

/// Pasa los pasos hidráulicos de `s` a la placa de video. Con un emulador por
/// software no: sería más lento que la CPU.
pub fn accelerate(s: &mut Solver) -> HsResult<()> {
    let d = Device::open()?;
    if d.is_software() {
        return Err(engine(format!("{} es un emulador", d.name())));
    }
    d.accelerate(s)
}

struct Buffers {
    params: wgpu::Buffer,
    states: [wgpu::Buffer; 2],
    supply: wgpu::Buffer,
    moved: wgpu::Buffer,
    clock: wgpu::Buffer,
    sizes: wgpu::Buffer,
    bounds: wgpu::Buffer,
    accounts: wgpu::Buffer,
    peaks: wgpu::Buffer,
    mail: wgpu::Buffer,
    watch: wgpu::Buffer,
    orders: wgpu::Buffer,
}

/// Una pasada lista para despachar.
struct Pass {
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    /// Posición de su tamaño en `sizes`.
    size: u64,
}

const GRID: u64 = 0;
const EDGES: u64 = 12;
const ONE: u64 = 24;

pub struct Gpu {
    d: Device,
    b: Buffers,
    nx: usize,
    ny: usize,
    params: Params,
    clock: Clock,
    bounds: Vec<Bound>,
    edge_count: usize,
    /// Pasadas de un paso, en orden.
    step: Vec<Pass>,
    track: Pass,
    pack: Pass,
    unpack: Pass,
    order: Pass,
    watch: Option<Pass>,
    orders: BTreeMap<u32, u32>,
    order_capacity: usize,
    watched: Vec<u32>,
    /// Segundos que tarda un paso, medidos.
    pace: f64,
}

impl Gpu {
    fn new(d: Device, s: &Setup) -> HsResult<Self> {
        if s.params.equations != Equations::Full || s.params.order != Order::Second {
            return Err(HsError::InvalidInput(
                "la placa de video sólo calcula las ecuaciones completas de segundo orden".into(),
            ));
        }
        let (nx, ny) = (s.nx, s.ny);
        let (n, nodes) = (nx * ny, (nx + 1) * (ny + 1));
        let need = (nodes * 32) as u64;
        let limits = d.device.limits();
        if need > limits.max_storage_buffer_binding_size || need > limits.max_buffer_size {
            return Err(HsError::InvalidInput(format!(
                "la malla de {n} celdas no entra en la memoria de la placa de video"
            )));
        }
        let make = |label, bytes: usize, usage| {
            d.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes.max(16) as u64,
                usage: usage | Use::STORAGE | Use::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let filled = |label, bytes: &[u8]| {
            d.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    // Los vacíos llevan un elemento que nadie lee.
                    contents: if bytes.is_empty() { &[0; 48] } else { bytes },
                    usage: Use::STORAGE | Use::COPY_DST,
                })
        };

        let cells: Vec<[u32; 4]> = (0..n)
            .map(|c| {
                let (whole, part) = split(s.bed[c]);
                let manning = s.manning[c] as f32;
                [
                    whole as u32,
                    part,
                    manning.to_bits(),
                    u32::from(s.active[c]),
                ]
            })
            .collect();
        let edges: Vec<Edge> = s
            .edges
            .iter()
            .map(|e| {
                let node = e.cell / nx * (nx + 1) + e.cell % nx;
                let next = if e.x_axis { 1 } else { nx + 1 };
                Edge {
                    cell: e.cell as u32,
                    side: u32::from(!e.x_axis) | u32::from(!e.forward) << 1,
                    bound: e.boundary as u32,
                    node: (node + if e.forward { next } else { 0 }) as u32,
                }
            })
            .collect();
        let mut curve: Vec<[f32; 2]> = Vec::new();
        let mut bounds = Vec::new();
        for (k, b) in s.boundaries.iter().enumerate() {
            let of = |e: &&AccelEdge| e.boundary == k;
            let mut out = Bound {
                first: s.edges.iter().take_while(|e| e.boundary < k).count() as u32,
                count: s.edges.iter().filter(of).count() as u32,
                ..Zeroable::zeroed()
            };
            out.kind = match b {
                Boundary::FreeFall => 0,
                Boundary::NormalDepth { slope } => {
                    out.slope = *slope as f32;
                    1
                }
                Boundary::Discharge(_) => 2,
                Boundary::Stage(_) => 3,
                Boundary::Rating(c) => {
                    out.curve = curve.len() as u32;
                    out.curve_count = c.points.len() as u32;
                    let at = |p: &(f64, f64)| [(p.0 - s.datum) as f32, p.1 as f32];
                    curve.extend(c.points.iter().map(at));
                    4
                }
            };
            bounds.push(out);
        }
        let params = Params {
            nx: nx as u32,
            ny: ny as u32,
            edges: edges.len() as u32,
            bounds: bounds.len() as u32,
            dx: s.dx as f32,
            h_dry: s.params.h_dry as f32,
            courant: s.params.courant as f32,
            dt_max: s.params.dt_max as f32,
            source_dt: s.params.source_dt as f32,
            ..Zeroable::zeroed()
        };
        let out = Use::COPY_SRC;
        let b = Buffers {
            params: d
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("params"),
                    contents: bytemuck::bytes_of(&params),
                    usage: Use::UNIFORM | Use::COPY_DST,
                }),
            states: [make("estado", n * 16, out), make("estado 2", n * 16, out)],
            supply: make("entregable", n * 4, out),
            moved: make("agua por cara", nodes * 8, out),
            clock: make("reloj", size_of::<Clock>(), out),
            sizes: make("tamaños", 36, Use::INDIRECT),
            bounds: filled("bordes", cast_slice(&bounds)),
            accounts: make("volumen por cara de borde", edges.len() * 16, out),
            peaks: make("máximos", n * 20, out),
            mail: make("intercambio", n * 8, out),
            watch: make("celdas vigiladas", 16, out),
            orders: make("cambios", 16, out),
        };
        let cells = filled("terreno", cast_slice(&cells));
        let faces = make("caras", nodes * 32, out);
        let edge_list = filled("caras de borde", cast_slice(&edges));
        let curve = filled("curvas", cast_slice(&curve));

        let shader = d
            .device
            .create_shader_module(wgpu::include_wgsl!("step.wgsl"));
        let pass = |entry: &str, size, used: &[(u32, &wgpu::Buffer)]| {
            make_pass(&d.device, &shader, entry, size, used)
        };
        let (p, clock, st) = (&b.params, &b.clock, &b.states);
        let track = |from| {
            let used = [(0, p), (2, from), (7, clock), (13, &b.peaks)];
            pass("track_pass", GRID, &used)
        };
        let mut step = vec![
            track(&st[0]),
            pass("clock_pass", ONE, &[(0, p), (7, clock), (8, &b.sizes)]),
        ];
        for (from, into, first) in [(&st[0], &st[1], true), (&st[1], &st[0], false)] {
            let (shift, update) = if first {
                ("move_first", "update_first")
            } else {
                ("move_second", "update_second")
            };
            step.push(pass(
                "face_pass",
                GRID,
                &[(0, p), (1, &cells), (2, from), (4, &faces)],
            ));
            if bounds.iter().any(|b| b.kind == 2 || b.kind == 4) {
                step.push(pass(
                    "share_pass",
                    ONE,
                    &[
                        (0, p),
                        (1, &cells),
                        (2, from),
                        (7, clock),
                        (9, &edge_list),
                        (10, &b.bounds),
                        (11, &curve),
                    ],
                ));
            }
            if !edges.is_empty() {
                step.push(pass(
                    "edge_pass",
                    EDGES,
                    &[
                        (0, p),
                        (1, &cells),
                        (2, from),
                        (4, &faces),
                        (7, clock),
                        (9, &edge_list),
                        (10, &b.bounds),
                    ],
                ));
            }
            step.push(pass(
                "limit_pass",
                GRID,
                &[
                    (0, p),
                    (1, &cells),
                    (2, from),
                    (4, &faces),
                    (5, &b.supply),
                    (7, clock),
                ],
            ));
            step.push(pass(
                shift,
                GRID,
                &[
                    (0, p),
                    (4, &faces),
                    (5, &b.supply),
                    (6, &b.moved),
                    (7, clock),
                ],
            ));
            step.push(pass(
                update,
                GRID,
                &[
                    (0, p),
                    (1, &cells),
                    (2, from),
                    (3, into),
                    (4, &faces),
                    (5, &b.supply),
                    (6, &b.moved),
                    (7, clock),
                ],
            ));
        }
        if !edges.is_empty() {
            step.push(pass(
                "account_pass",
                EDGES,
                &[(0, p), (6, &b.moved), (9, &edge_list), (12, &b.accounts)],
            ));
        }
        let track = track(&st[0]);
        let pack = pass("pack_pass", GRID, &[(0, p), (2, &st[0]), (14, &b.mail)]);
        let unpack = pass("unpack_pass", GRID, &[(0, p), (3, &st[0]), (14, &b.mail)]);
        let order = pass("order_pass", ONE, &[(0, p), (3, &st[0]), (15, &b.orders)]);
        Ok(Self {
            nx,
            ny,
            params,
            clock: Clock {
                dt_min: f32::MAX,
                ..Zeroable::zeroed()
            },
            bounds,
            edge_count: edges.len(),
            step,
            track,
            pack,
            unpack,
            order,
            watch: None,
            orders: BTreeMap::new(),
            order_capacity: 2,
            watched: Vec::new(),
            pace: 0.0,
            d,
            b,
        })
    }

    fn sizes(&self) -> [u32; 9] {
        // Las pasadas de caras cubren una fila y una columna más.
        let [gx, gy] = [
            (self.nx + 1).div_ceil(GROUP[0]) as u32,
            (self.ny + 1).div_ceil(GROUP[1]) as u32,
        ];
        let e = self.edge_count.div_ceil(64) as u32;
        [gx, gy, 1, e, 1, 1, 1, 1, 1]
    }

    fn put(&self, b: &wgpu::Buffer, data: &[u8]) {
        if !data.is_empty() {
            self.d.queue.write_buffer(b, 0, data);
        }
    }

    /// Ejecuta pasadas sueltas sobre toda la malla.
    fn dispatch(&self, passes: &[&Pass], groups: Option<u32>) {
        self.put(&self.b.sizes, cast_slice(&self.sizes()));
        let mut enc = self.d.device.create_command_encoder(&Default::default());
        {
            let mut c = enc.begin_compute_pass(&Default::default());
            for p in passes {
                p.bind(&mut c);
                match groups {
                    Some(n) => c.dispatch_workgroups(n, 1, 1),
                    None => c.dispatch_workgroups_indirect(&self.b.sizes, p.size),
                }
            }
        }
        self.d.queue.submit([enc.finish()]);
    }

    /// Copia a la CPU el comienzo de varios buffers.
    fn read(&self, from: &[(&wgpu::Buffer, usize)]) -> HsResult<Vec<Vec<u8>>> {
        let mut enc = self.d.device.create_command_encoder(&Default::default());
        let copies: Vec<_> = from
            .iter()
            .map(|(b, bytes)| {
                let to = self.d.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("lectura"),
                    size: (*bytes).max(4) as u64,
                    usage: Use::COPY_DST | Use::MAP_READ,
                    mapped_at_creation: false,
                });
                enc.copy_buffer_to_buffer(b, 0, &to, 0, *bytes as u64);
                to
            })
            .collect();
        self.d.queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        for c in &copies {
            let tx = tx.clone();
            c.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        }
        self.d
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(engine)?;
        for _ in &copies {
            rx.recv().map_err(engine)?.map_err(engine)?;
        }
        copies
            .iter()
            .zip(from)
            .map(|(c, (_, bytes))| {
                let r = c.slice(..).get_mapped_range().map_err(engine)?;
                Ok(r[..*bytes].to_vec())
            })
            .collect()
    }

    fn cells(&self) -> usize {
        self.nx * self.ny
    }

    fn send_orders(&mut self) {
        if self.orders.is_empty() {
            return;
        }
        let list: Vec<[u32; 2]> = self.orders.iter().map(|(c, h)| [*c, *h]).collect();
        self.orders.clear();
        if list.len() > self.order_capacity {
            self.order_capacity = list.len().next_power_of_two();
            self.b.orders = self.d.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cambios"),
                size: self.order_capacity as u64 * 8,
                usage: Use::STORAGE | Use::COPY_DST,
                mapped_at_creation: false,
            });
            let used = [
                (0, &self.b.params),
                (3, &self.b.states[0]),
                (15, &self.b.orders),
            ];
            self.order.group = make_group(&self.d.device, &self.order.pipeline, &used);
        }
        self.params.ordered = list.len() as u32;
        self.put(&self.b.params, bytemuck::bytes_of(&self.params));
        self.put(&self.b.orders, cast_slice(&list));
        self.dispatch(&[&self.order], Some(list.len().div_ceil(64) as u32));
    }
}

impl Pass {
    fn bind(&self, c: &mut wgpu::ComputePass) {
        c.set_pipeline(&self.pipeline);
        c.set_bind_group(0, &self.group, &[]);
    }
}

fn make_group(
    device: &wgpu::Device,
    pipeline: &wgpu::ComputePipeline,
    used: &[(u32, &wgpu::Buffer)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = used
        .iter()
        .map(|(binding, b)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: b.as_entire_binding(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

fn make_pass(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    entry: &str,
    size: u64,
    used: &[(u32, &wgpu::Buffer)],
) -> Pass {
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: None,
        module: shader,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    });
    Pass {
        group: make_group(device, &pipeline, used),
        pipeline,
        size,
    }
}

impl Accelerator for Gpu {
    fn device(&self) -> &str {
        &self.d.name
    }

    fn load(&mut self, s: &AccelState) -> HsResult<()> {
        let state: Vec<[u32; 4]> = s
            .depth
            .iter()
            .zip(&s.discharge)
            .zip(&s.retained)
            .map(|((h, q), r)| [*h, q[0].to_bits(), q[1].to_bits(), r.to_bits()])
            .collect();
        // Las celdas inactivas no se tocan nunca: los dos estados empiezan
        // iguales.
        for b in &self.b.states {
            self.put(b, cast_slice(&state));
        }
        let none = [0.0f32, 0.0, 0.0, -1.0, 0.0];
        self.put(&self.b.peaks, cast_slice(&vec![none; self.cells()]));
        self.put(
            &self.b.accounts,
            cast_slice(&vec![0u32; 4 * self.edge_count]),
        );
        self.orders.clear();
        Ok(())
    }

    fn watch(&mut self, cells: &[usize]) -> HsResult<()> {
        if cells.is_empty() {
            self.watch = None;
            self.watched.clear();
            return Ok(());
        }
        let list: Vec<[u32; 2]> = cells.iter().map(|c| [*c as u32, 0]).collect();
        self.b.watch = self
            .d
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("celdas vigiladas"),
                contents: cast_slice(&list),
                usage: Use::STORAGE,
            });
        self.params.watched = cells.len() as u32;
        self.put(&self.b.params, bytemuck::bytes_of(&self.params));
        let shader = self
            .d
            .device
            .create_shader_module(wgpu::include_wgsl!("step.wgsl"));
        self.watch = Some(make_pass(
            &self.d.device,
            &shader,
            "watch_pass",
            ONE,
            &[
                (0, &self.b.params),
                (2, &self.b.states[0]),
                (14, &self.b.mail),
                (15, &self.b.watch),
            ],
        ));
        self.watched = vec![0; cells.len()];
        Ok(())
    }

    fn watched(&self) -> &[u32] {
        &self.watched
    }

    fn set_depth(&mut self, cell: usize, depth: u32) {
        self.orders.insert(cell as u32, depth);
    }

    fn advance(&mut self, w: &Window) -> HsResult<Advance> {
        self.send_orders();
        for (b, f) in self.bounds.iter_mut().zip(w.forcing) {
            (b.whole, b.part) = split(f.level[0]);
            b.rise = (f.level[1] - f.level[0]) as f32;
            [b.q0, b.q1] = f.discharge.map(|q| q as f32);
        }
        self.put(&self.b.bounds, cast_slice(&self.bounds));
        self.clock = Clock {
            start: w.start as f32,
            length: w.seconds as f32,
            pause: w.pause as f32,
            dt_min: f32::MAX,
            edge_first: w.edge_depth[0] as f32,
            edge_last: w.edge_depth[1] as f32,
            ..Zeroable::zeroed()
        };
        self.put(&self.b.clock, bytemuck::bytes_of(&self.clock));
        loop {
            // El paso anterior da una idea de cuántos faltan.
            let end = self.clock.length.min(self.clock.pause);
            let left = if self.clock.dt > 0.0 {
                ((end - self.clock.elapsed) / self.clock.dt).ceil() as usize + 1
            } else {
                4
            };
            let afford = if self.pace > 0.0 {
                (SUBMIT / self.pace) as usize
            } else {
                1
            };
            let n = if w.pause <= 0.0 {
                1
            } else {
                left.min(afford.clamp(1, MAX_BATCH))
            };
            let before = self.clock.steps;
            let started = Instant::now();
            self.put(&self.b.sizes, cast_slice(&self.sizes()));
            let mut enc = self.d.device.create_command_encoder(&Default::default());
            {
                let mut c = enc.begin_compute_pass(&Default::default());
                for _ in 0..n {
                    for p in &self.step {
                        p.bind(&mut c);
                        // La que elige el paso escribe los tamaños de las
                        // demás: no puede depender de ellos.
                        if std::ptr::eq(p, &self.step[1]) {
                            c.dispatch_workgroups(1, 1, 1);
                        } else {
                            c.dispatch_workgroups_indirect(&self.b.sizes, p.size);
                        }
                    }
                }
                if let Some(p) = &self.watch {
                    p.bind(&mut c);
                    c.dispatch_workgroups(self.watched.len().div_ceil(64) as u32, 1, 1);
                }
            }
            self.d.queue.submit([enc.finish()]);
            let mut wanted = vec![(&self.b.clock, size_of::<Clock>())];
            if self.watch.is_some() {
                wanted.push((&self.b.mail, 4 * self.watched.len()));
            }
            let got = self.read(&wanted)?;
            self.clock = bytemuck::pod_read_unaligned(&got[0]);
            if let Some(m) = got.get(1) {
                self.watched = bytemuck::pod_collect_to_vec(m);
            }
            if self.clock.status == 2 {
                return Err(engine(
                    "la solución dejó de ser finita o el tirante pasó de 240 m",
                ));
            }
            let did = self.clock.steps - before;
            if did > 0 {
                let pace = started.elapsed().as_secs_f64() / f64::from(did);
                self.pace = if self.pace > 0.0 {
                    0.5 * (self.pace + pace)
                } else {
                    pace
                };
            }
            if self.clock.elapsed >= end {
                break;
            }
            if did == 0 {
                return Err(engine("el cálculo no avanza"));
            }
        }
        let c = &self.clock;
        Ok(Advance {
            seconds: if c.elapsed >= c.length {
                w.seconds
            } else {
                c.elapsed.into()
            },
            steps: u64::from(c.steps),
            dt: c.dt.into(),
            dt_min: c.dt_min.into(),
            max_froude: f32::from_bits(c.froude).into(),
            drained: c.drained.into(),
            clipped: c.clipped.into(),
            above_curve: c.above.into(),
        })
    }

    fn depths(&mut self) -> HsResult<Vec<u32>> {
        self.send_orders();
        self.dispatch(&[&self.pack], None);
        let got = self.read(&[(&self.b.mail, 4 * self.cells())])?;
        Ok(bytemuck::pod_collect_to_vec(&got[0]))
    }

    fn set_depths(&mut self, depth: &[u32], retained: &[f32]) -> HsResult<()> {
        self.d
            .queue
            .write_buffer(&self.b.mail, 0, cast_slice(depth));
        self.d
            .queue
            .write_buffer(&self.b.mail, 4 * self.cells() as u64, cast_slice(retained));
        self.dispatch(&[&self.unpack], None);
        Ok(())
    }

    fn snapshot(&mut self) -> HsResult<Snapshot> {
        self.send_orders();
        // Los máximos se miden al empezar cada paso: falta el último estado.
        self.dispatch(&[&self.track], None);
        let n = self.cells();
        let got = self.read(&[
            (&self.b.states[0], 16 * n),
            (&self.b.peaks, 20 * n),
            (&self.b.accounts, 16 * self.edge_count),
        ])?;
        self.put(
            &self.b.accounts,
            cast_slice(&vec![0u32; 4 * self.edge_count]),
        );
        let state: Vec<[u32; 4]> = bytemuck::pod_collect_to_vec(&got[0]);
        let edges: Vec<[u32; 4]> = bytemuck::pod_collect_to_vec(&got[2]);
        let wide = |lo: u32, hi: u32| u64::from(hi) << 32 | u64::from(lo);
        Ok(Snapshot {
            depth: state.iter().map(|s| s[0]).collect(),
            discharge: state
                .iter()
                .map(|s| [f32::from_bits(s[1]), f32::from_bits(s[2])])
                .collect(),
            peaks: bytemuck::pod_collect_to_vec(&got[1]),
            edges: edges
                .iter()
                .map(|e| [wide(e[0], e[1]), wide(e[2], e[3])])
                .collect(),
        })
    }
}
