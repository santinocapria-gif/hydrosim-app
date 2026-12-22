//! Malla del modelo en la GPU: fondo, dos instantes de resultados y trazadores.

use crate::LocalFrame;
use hs_core::{HsError, HsResult};

/// Cantidad de partículas trazadoras.
pub const PARTICLES: u32 = 32_768;
const PARTICLE_BYTES: u64 = 32;

/// Malla regular con origen en la esquina noroeste.
#[derive(Debug, Clone, Copy)]
pub struct GridView<'a> {
    pub nx: usize,
    pub ny: usize,
    pub dx: f64,
    pub origin: [f64; 2],
    /// Cota de fondo por celda; `NaN` fuera del dominio.
    pub bed: &'a [f32],
}

/// Un instante guardado por la simulación.
#[derive(Debug, Clone, Copy)]
pub struct State<'a> {
    /// Identifica el contenido: con la misma clave no se vuelve a subir.
    pub key: u64,
    /// Tirante, velocidad este, velocidad norte y un valor sin uso. Sin `NaN`.
    pub cells: &'a [[f32; 4]],
}

pub(crate) struct GridLayer {
    pub nx: u32,
    pub ny: u32,
    pub dx: f32,
    /// Esquina noroeste en coordenadas locales.
    pub corner: [f32; 2],
    /// Cotas más baja y más alta del fondo.
    z: [f32; 2],
    states: [wgpu::Texture; 2],
    /// Tirante más grande de cada textura.
    depth: [f32; 2],
    keys: [Option<u64>; 2],
    /// Qué textura es el primer instante.
    first: usize,
    /// Enlaces con cada textura como primer instante.
    groups: [wgpu::BindGroup; 2],
    pub particles: wgpu::Buffer,
    pub particle_group: wgpu::BindGroup,
}

pub(crate) fn texture(
    device: &wgpu::Device,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Sube una textura por franjas: `row` agrega cada fila. De una sola vez, una
/// malla grande pasaría el tamaño máximo de un buffer.
pub(crate) fn upload<T: bytemuck::Pod>(
    queue: &wgpu::Queue,
    t: &wgpu::Texture,
    mut row: impl FnMut(usize, &mut Vec<T>),
) {
    const ROWS: u32 = 256;
    let mut data = Vec::new();
    for from in (0..t.height()).step_by(ROWS as usize) {
        let rows = ROWS.min(t.height() - from);
        data.clear();
        for j in from..from + rows {
            row(j as usize, &mut data);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: 0,
                    y: from,
                    z: 0,
                },
                ..t.as_image_copy()
            },
            bytemuck::cast_slice(&data),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(t.width() * size_of::<T>() as u32),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: t.width(),
                height: rows,
                depth_or_array_layers: 1,
            },
        );
    }
}

impl GridLayer {
    /// Celda única e inactiva: ocupa el lugar mientras no hay resultados.
    pub fn empty(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals: &wgpu::Buffer,
        layouts: [&wgpu::BindGroupLayout; 2],
    ) -> Self {
        let view = GridView {
            nx: 1,
            ny: 1,
            dx: 1.0,
            origin: [0.0; 2],
            bed: &[f32::NAN],
        };
        Self::build(
            device,
            queue,
            globals,
            layouts,
            &view,
            LocalFrame::default(),
        )
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals: &wgpu::Buffer,
        layouts: [&wgpu::BindGroupLayout; 2],
        g: &GridView,
        frame: LocalFrame,
    ) -> HsResult<Self> {
        let max = device.limits().max_texture_dimension_2d as usize;
        if g.nx == 0 || g.ny == 0 || g.bed.len() != g.nx * g.ny {
            return Err(HsError::InvalidInput("malla 3D inconsistente".into()));
        }
        if g.nx.max(g.ny) > max {
            return Err(HsError::InvalidInput(format!(
                "la malla ({} × {} celdas) supera los {max} por lado que admite la placa",
                g.nx, g.ny
            )));
        }
        Ok(Self::build(device, queue, globals, layouts, g, frame))
    }

    fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals: &wgpu::Buffer,
        layouts: [&wgpu::BindGroupLayout; 2],
        g: &GridView,
        frame: LocalFrame,
    ) -> Self {
        let size = (g.nx as u32, g.ny as u32);
        let bed = texture(device, size, wgpu::TextureFormat::R32Float, "bed");
        let mut z = [f32::INFINITY, f32::NEG_INFINITY];
        upload(queue, &bed, |j, row: &mut Vec<f32>| {
            row.extend(g.bed[j * g.nx..][..g.nx].iter().map(|b| {
                if b.is_nan() {
                    return -1e30;
                }
                let b = (*b as f64 - frame.z_ref) as f32;
                z = [z[0].min(b), z[1].max(b)];
                b
            }));
        });
        let states =
            [(); 2].map(|_| texture(device, size, wgpu::TextureFormat::Rgba32Float, "state"));
        let views = [&bed, &states[0], &states[1]].map(|t| t.create_view(&Default::default()));
        let group = |a: usize, b: usize| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("scene"),
                layout: layouts[0],
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: globals.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&views[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&views[a]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&views[b]),
                    },
                ],
            })
        };
        let groups = [group(1, 2), group(2, 1)];
        let particles = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particles"),
            size: PARTICLES as u64 * PARTICLE_BYTES,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let particle_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particles"),
            layout: layouts[1],
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: particles.as_entire_binding(),
            }],
        });
        Self {
            nx: size.0,
            ny: size.1,
            dx: g.dx as f32,
            corner: [
                (g.origin[0] - frame.origin_xy.0) as f32,
                (g.origin[1] - frame.origin_xy.1) as f32,
            ],
            states,
            z,
            depth: [0.0; 2],
            keys: [None; 2],
            first: 0,
            groups,
            particles,
            particle_group,
        }
        .seeded(queue)
    }

    fn seeded(self, queue: &wgpu::Queue) -> Self {
        self.restart_particles(queue);
        self
    }

    /// Deja sólo las semillas: nacen todas en el próximo avance.
    pub fn restart_particles(&self, queue: &wgpu::Queue) {
        let seeds: Vec<[u32; 8]> = (0..PARTICLES)
            .map(|k| {
                [
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    k.wrapping_mul(2_654_435_761) ^ 0x5bd1_e995,
                    0,
                ]
            })
            .collect();
        queue.write_buffer(&self.particles, 0, bytemuck::cast_slice(&seeds));
    }

    /// Deja listos los dos instantes entre los que se dibuja. Al avanzar, el
    /// segundo pasa a ser el primero sin volver a subirse.
    pub fn show(&mut self, queue: &wgpu::Queue, a: State, b: State) -> HsResult<()> {
        let n = (self.nx * self.ny) as usize;
        if a.cells.len() != n || b.cells.len() != n {
            return Err(HsError::InvalidInput(
                "el resultado no corresponde a la malla 3D".into(),
            ));
        }
        if self.keys[self.first] != Some(a.key) {
            if self.keys[1 - self.first] == Some(a.key) {
                self.first = 1 - self.first;
            } else {
                // Se conserva la que ya sirva como segundo instante.
                if self.keys[self.first] == Some(b.key) {
                    self.first = 1 - self.first;
                }
                self.put(queue, self.first, a);
            }
        }
        if a.key != b.key && self.keys[1 - self.first] != Some(b.key) {
            self.put(queue, 1 - self.first, b);
        }
        Ok(())
    }

    fn put(&mut self, queue: &wgpu::Queue, slot: usize, s: State) {
        let n = self.nx as usize;
        let mut depth = 0f32;
        upload(queue, &self.states[slot], |j, row: &mut Vec<[f32; 4]>| {
            let cells = &s.cells[j * n..][..n];
            depth = cells.iter().fold(depth, |h, c| h.max(c[0]));
            row.extend_from_slice(cells);
        });
        self.depth[slot] = depth;
        self.keys[slot] = Some(s.key);
    }

    pub fn has_state(&self) -> bool {
        self.keys[self.first].is_some()
    }

    /// Cotas entre las que hay algo para dibujar.
    pub fn z_range(&self) -> [f32; 2] {
        [self.z[0], self.z[1] + self.depth[0].max(self.depth[1])]
    }

    pub fn group(&self) -> &wgpu::BindGroup {
        &self.groups[self.first]
    }
}
