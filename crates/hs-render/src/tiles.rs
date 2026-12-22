//! Terreno en la GPU por mosaicos: con todo el detalle cerca de la cámara y
//! menos cuanto más lejos.
//!
//! Árbol cuaternario con transición continua entre niveles (Strugar, 2009,
//! «Continuous Distance-Dependent Level of Detail for Rendering Heightmaps»).
//! Cada nivel usa uno de cada `2^n` puntos hasta la distancia en que esa
//! separación se ve de [`PIXELS`] píxeles; al acercarse a ella, los puntos
//! impares se corren hasta los pares y coinciden con el nivel siguiente.

use crate::TerrainMesh;
use crate::grid::{texture, upload};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

/// Celdas por lado de un mosaico (igual que en `scene.wgsl`).
pub(crate) const TILE: u32 = 64;
/// Separación máxima en pantalla entre los puntos dibujados.
const PIXELS: f32 = 3.0;
/// Alcance mínimo de cada nivel, en mosaicos suyos. Con menos, dos niveles no
/// consecutivos podrían tocarse o la transición no terminaría a tiempo.
const MIN_REACH: f32 = 4.0;

/// Mosaico que se dibuja: primer punto, uno de cada cuántos, y si es del último
/// nivel (que no tiene a cuál pasar).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct Tile {
    pub at: [u32; 2],
    pub step: u32,
    pub last: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Ground {
    corner: [f32; 2],
    cell: [f32; 2],
    size: [i32; 2],
    /// Alcance del nivel más fino (m).
    reach: f32,
    /// Altura de la cámara por encima (o por debajo) de todo el terreno.
    above: f32,
}

/// Lo que hace falta para elegir los mosaicos.
#[derive(Clone, Copy)]
pub(crate) struct View {
    pub eye: Vec3,
    pub view_proj: Mat4,
    /// Tamaño de un píxel por metro de distancia.
    pub pixel: f32,
    /// Cotas más baja y más alta, con exageración.
    pub z: [f32; 2],
}

/// Si una caja puede verse: no queda entera afuera de un mismo lado.
pub(crate) fn visible(m: &Mat4, lo: Vec3, hi: Vec3) -> bool {
    let corners = [0, 1, 2, 3, 4, 5, 6, 7].map(|k| {
        let pick = |bit: u32, a: f32, b: f32| if k & bit == 0 { a } else { b };
        *m * Vec3::new(
            pick(1, lo.x, hi.x),
            pick(2, lo.y, hi.y),
            pick(4, lo.z, hi.z),
        )
        .extend(1.0)
    });
    let out: [fn(&glam::Vec4) -> bool; 5] = [
        |c| c.x > c.w,
        |c| c.x < -c.w,
        |c| c.y > c.w,
        |c| c.y < -c.w,
        |c| c.w <= 0.0,
    ];
    !out.iter().any(|f| corners.iter().all(f))
}

/// Terreno de `size` puntos con el primero en `corner`.
#[derive(Clone, Copy)]
struct Extent {
    size: [u32; 2],
    cell: [f32; 2],
    corner: [f32; 2],
}

impl Extent {
    fn above(v: &View) -> f32 {
        (v.eye.z - v.z[1]).max(v.z[0] - v.eye.z).max(0.0)
    }

    fn reach(&self, v: &View) -> f32 {
        let cell = self.cell[0].max(self.cell[1]);
        cell * (1.0 / (v.pixel * PIXELS)).max(MIN_REACH * TILE as f32)
    }

    /// Mosaicos visibles y con qué detalle.
    fn select(&self, v: &View) -> Vec<Tile> {
        let mut out = Vec::new();
        let side = (self.size[0].max(self.size[1]) - 1).max(1);
        let top = side.div_ceil(TILE).next_power_of_two();
        self.visit(v, self.reach(v), [0, 0], top, top, &mut out);
        out
    }

    fn visit(&self, v: &View, reach: f32, at: [u32; 2], step: u32, top: u32, out: &mut Vec<Tile>) {
        if at[0] + 1 >= self.size[0] || at[1] + 1 >= self.size[1] {
            return;
        }
        let end = [0, 1].map(|k| (at[k] + step * TILE).min(self.size[k] - 1));
        let x = [at[0], end[0]].map(|i| self.corner[0] + i as f32 * self.cell[0]);
        let y = [end[1], at[1]].map(|j| self.corner[1] - j as f32 * self.cell[1]);
        let lo = Vec3::new(x[0], y[0], v.z[0]);
        let hi = Vec3::new(x[1], y[1], v.z[1]);
        if !visible(&v.view_proj, lo, hi) {
            return;
        }
        let away = |k: usize| (lo[k] - v.eye[k]).max(v.eye[k] - hi[k]).max(0.0);
        let d = Vec3::new(away(0), away(1), Self::above(v)).length();
        // Más cerca que el alcance del nivel más fino que sigue: se divide.
        if step > 1 && d < reach * (step / 2) as f32 {
            let half = step / 2 * TILE;
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let at = [at[0] + i * half, at[1] + j * half];
                self.visit(v, reach, at, step / 2, top, out);
            }
        } else {
            out.push(Tile {
                at,
                step,
                last: u32::from(step == top),
            });
        }
    }
}

pub(crate) struct Terrain {
    extent: Extent,
    pub z_range: f32,
    info: wgpu::Buffer,
    pub tiles: wgpu::Buffer,
    pub group: wgpu::BindGroup,
}

pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("terrain"),
        entries: &[
            entry(
                1,
                wgpu::ShaderStages::VERTEX,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(
                2,
                wgpu::ShaderStages::VERTEX,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
        ],
    })
}

/// Índices de un mosaico.
pub(crate) fn indices() -> Vec<u16> {
    let side = TILE + 1;
    (0..TILE * TILE)
        .flat_map(|k| {
            let a = k / TILE * side + k % TILE;
            [a, a + side, a + 1, a + 1, a + side, a + side + 1]
        })
        .map(|i| i as u16)
        .collect()
}

impl Terrain {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        m: &TerrainMesh,
    ) -> Self {
        let size = m.size.map(|n| n as u32);
        let heights = texture(
            device,
            (size[0], size[1]),
            wgpu::TextureFormat::R32Float,
            "terrain",
        );
        upload(queue, &heights, |j, row: &mut Vec<f32>| {
            row.extend((0..m.size[0]).map(|i| {
                let z = m.z(i, j);
                if z.is_nan() { -1e30 } else { z }
            }));
        });
        let info = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain"),
            size: size_of::<Ground>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: info.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &heights.create_view(&Default::default()),
                    ),
                },
            ],
        });
        Self {
            extent: Extent {
                size,
                cell: m.cell,
                corner: m.corner,
            },
            z_range: m.z_range as f32,
            info,
            tiles: tile_buffer(device, 256),
            group,
        }
    }

    /// Elige los mosaicos de esta vista y devuelve cuántos son.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, v: &View) -> u32 {
        let e = self.extent;
        let tiles = e.select(v);
        let bytes: &[u8] = bytemuck::cast_slice(&tiles);
        if bytes.len() as u64 > self.tiles.size() {
            self.tiles = tile_buffer(device, tiles.len().next_power_of_two());
        }
        queue.write_buffer(&self.tiles, 0, bytes);
        let info = Ground {
            corner: e.corner,
            cell: e.cell,
            size: e.size.map(|n| n as i32),
            reach: e.reach(v),
            above: Extent::above(v),
        };
        queue.write_buffer(&self.info, 0, bytemuck::bytes_of(&info));
        tiles.len() as u32
    }
}

fn tile_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("terrain tiles"),
        size: (count * size_of::<Tile>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OrbitCamera;

    const N: u32 = 6000;

    fn view(distance: f32, pitch: f32, yaw: f32) -> View {
        let mut c = OrbitCamera::framing(N as f32);
        (c.distance, c.pitch, c.yaw) = (distance, pitch, yaw);
        View {
            eye: c.eye(),
            view_proj: c.view_proj_reversed(1.6),
            pixel: c.pixel_size(1000),
            z: [0.0, 40.0],
        }
    }

    fn extent() -> Extent {
        Extent {
            size: [N, N - 700],
            cell: [1.0; 2],
            corner: [-(N as f32) / 2.0, N as f32 / 2.0],
        }
    }

    /// Distancia que usa el sombreador para un punto.
    fn distance(e: &Extent, v: &View, p: [u32; 2]) -> f32 {
        let x = e.corner[0] + p[0].min(e.size[0] - 1) as f32 * e.cell[0];
        let y = e.corner[1] - p[1].min(e.size[1] - 1) as f32 * e.cell[1];
        Vec3::new(x - v.eye.x, y - v.eye.y, Extent::above(v)).length()
    }

    fn morph(reach: f32, step: u32, d: f32) -> f32 {
        let end = reach * step as f32;
        ((d / end - 0.86) / 0.14).clamp(0.0, 1.0)
    }

    /// En el borde entre dos niveles, el fino ya tomó la forma del grueso y el
    /// grueso todavía no empezó a cambiar: no quedan grietas.
    #[test]
    fn neighbouring_levels_match_at_their_border() {
        let e = extent();
        for (distance_m, pitch) in [(300.0, 0.3), (900.0, 1.2), (4000.0, 0.5), (20.0, 0.1)] {
            let v = view(distance_m, pitch, 0.7);
            let reach = e.reach(&v);
            // Sin recorte por la pantalla, para ver todos los bordes.
            let all = View {
                view_proj: Mat4::from_scale(Vec3::splat(1e-9)),
                ..v
            };
            let tiles = e.select(&all);
            let mut borders = 0;
            for a in &tiles {
                for b in tiles.iter().filter(|b| b.step > a.step) {
                    let (sa, sb) = (a.step * TILE, b.step * TILE);
                    for k in 0..=TILE {
                        for p in [
                            [a.at[0], a.at[1] + k * a.step],
                            [a.at[0] + sa, a.at[1] + k * a.step],
                            [a.at[0] + k * a.step, a.at[1]],
                            [a.at[0] + k * a.step, a.at[1] + sa],
                        ] {
                            let on = |k: usize| p[k] >= b.at[k] && p[k] <= b.at[k] + sb;
                            if !on(0) || !on(1) || p[0] >= N - 1 || p[1] >= N - 701 {
                                continue;
                            }
                            borders += 1;
                            assert_eq!(b.step, 2 * a.step, "saltea un nivel");
                            let d = distance(&e, &v, p);
                            assert!(morph(reach, a.step, d) > 0.999, "{a:?} {b:?}");
                            assert!(b.last == 1 || morph(reach, b.step, d) == 0.0);
                        }
                    }
                }
            }
            assert!(borders > 100 || distance_m > 3000.0, "{distance_m}");
            // Cubren todo el terreno, sin superponerse.
            let covered: u64 = tiles
                .iter()
                .map(|t| {
                    let side =
                        |k: usize| ((t.at[k] + t.step * TILE).min(e.size[k] - 1) - t.at[k]) as u64;
                    side(0) * side(1)
                })
                .sum();
            assert_eq!(covered, (e.size[0] as u64 - 1) * (e.size[1] as u64 - 1));
        }
    }

    #[test]
    fn draws_everything_up_close_and_little_from_afar() {
        let e = extent();
        let near = e.select(&view(200.0, 0.5, 0.0));
        assert!(near.iter().any(|t| t.step == 1));
        let far = e.select(&view(9000.0, 1.0, 0.0));
        assert!(far.iter().all(|t| t.step > 1));
        // El terreno completo tendría 7700 mosaicos.
        assert!(
            near.len() < 250 && far.len() < 250,
            "{} {}",
            near.len(),
            far.len()
        );
    }

    #[test]
    fn a_single_point_or_row_draws_nothing() {
        for size in [[1, 1], [1, 50], [50, 1]] {
            let e = Extent { size, ..extent() };
            assert!(e.select(&view(200.0, 0.5, 0.0)).is_empty());
        }
    }
}
