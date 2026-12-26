//! Render fuera de pantalla. Sin adaptador gráfico los tests se omiten.

use glam::Vec3;
use hs_gis::{GeoTransform, Raster};
use hs_render::colormap::{WATER, sample};
use hs_render::{
    GridView, LocalFrame, OrbitCamera, Overlay, PARTICLES, Rod, Scene, State, Style, TerrainMesh,
    Vertex, WaterColor,
};
use std::sync::{Arc, OnceLock};

const SIZE: (u32, u32) = (320, 240);

fn gpu() -> Option<&'static (wgpu::Device, wgpu::Queue)> {
    static GPU: OnceLock<Option<(wgpu::Device, wgpu::Queue)>> = OnceLock::new();
    GPU.get_or_init(|| {
        let adapter = pollster::block_on(
            wgpu::Instance::default().request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .inspect_err(|_| eprintln!("sin adaptador gráfico: test omitido"))
        .ok()?;
        pollster::block_on(adapter.request_device(&Default::default())).ok()
    })
    .as_ref()
}

fn read(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    copy: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::Buffer),
    bytes: u64,
) -> Vec<u8> {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    copy(&mut enc, &buf);
    queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    buf.slice(..).get_mapped_range().unwrap().to_vec()
}

/// Terreno plano de `n × n` celdas de 1 m, visto desde arriba.
struct Bench {
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    scene: Scene,
    camera: OrbitCamera,
    style: Style,
    n: usize,
    key: u64,
    pixels: Vec<u8>,
}

impl Bench {
    fn new(n: usize) -> Option<Self> {
        let (device, queue) = gpu()?;
        let mut scene = Scene::new(device, queue);
        scene
            .set_grid(
                device,
                queue,
                Some(&GridView {
                    nx: n,
                    ny: n,
                    dx: 1.0,
                    origin: [0.0, n as f64],
                    bed: &vec![10.0; n * n],
                }),
                LocalFrame {
                    origin_xy: (0.0, 0.0),
                    z_ref: 10.0,
                },
            )
            .unwrap();
        let mut camera = OrbitCamera::framing(n as f32);
        camera.target = Vec3::new(n as f32 / 2.0, n as f32 / 2.0, 0.0);
        camera.yaw = 0.0;
        camera.pitch = 89f32.to_radians();
        Some(Self {
            device,
            queue,
            scene,
            camera,
            style: Style {
                opacity: 1.0,
                ..Style::default()
            },
            n,
            key: 0,
            pixels: Vec::new(),
        })
    }

    fn cells(&self, f: impl Fn(usize, usize) -> [f32; 3]) -> Vec<[f32; 4]> {
        (0..self.n * self.n)
            .map(|k| {
                let [h, u, v] = f(k % self.n, k / self.n);
                [h, u, v, 0.0]
            })
            .collect()
    }

    fn states(&mut self, a: &[[f32; 4]], b: &[[f32; 4]]) {
        self.key += 2;
        let (a, b) = (
            State {
                key: self.key,
                cells: a,
            },
            State {
                key: self.key + 1,
                cells: b,
            },
        );
        self.scene.set_states(self.queue, a, b).unwrap();
    }

    fn draw(&mut self, elapsed: [f32; 2]) {
        self.scene.render(
            self.device,
            self.queue,
            SIZE,
            &self.camera,
            &self.style,
            elapsed,
        );
        let (size, pixels) = self.scene.read_pixels(self.device, self.queue).unwrap();
        assert_eq!(size, [SIZE.0, SIZE.1]);
        self.pixels = pixels;
    }

    /// Color en un punto local.
    fn at(&self, p: Vec3) -> [f32; 3] {
        Self::pixel(&self.pixels, self.offset(p))
    }

    fn pixel(pixels: &[u8], at: usize) -> [f32; 3] {
        [0, 1, 2].map(|k| pixels[at + k] as f32 / 255.0)
    }

    fn offset(&self, p: Vec3) -> usize {
        let (w, h) = SIZE;
        let q = self.camera.view_proj(w as f32 / h as f32).project_point3(p);
        let x = ((q.x * 0.5 + 0.5) * w as f32) as u32;
        let y = ((0.5 - q.y * 0.5) * h as f32) as u32;
        ((y * w + x) * 4) as usize
    }

    fn pixel_of(&self, i: usize, j: usize) -> usize {
        self.offset(Vec3::new(
            i as f32 + 0.5,
            self.n as f32 - j as f32 - 0.5,
            0.0,
        ))
    }

    /// Color del centro de la celda `(i, j)`, filas hacia el sur.
    fn cell(&self, i: usize, j: usize) -> [f32; 3] {
        Self::pixel(&self.pixels, self.pixel_of(i, j))
    }

    fn particles(&self) -> Vec<[f32; 8]> {
        let b = self.scene.particle_buffer();
        let bytes = read(
            self.device,
            self.queue,
            |enc, to| enc.copy_buffer_to_buffer(b, 0, to, 0, b.size()),
            b.size(),
        );
        bytemuck::cast_slice(&bytes).to_vec()
    }
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.02)
}

#[test]
fn water_shows_only_in_wet_cells_with_the_scale_color() {
    let Some(mut b) = Bench::new(20) else { return };
    b.draw([0.0; 2]);
    let dry = b.cell(15, 10);
    // Mitad oeste con agua, el resto seco salvo una celda suelta y otra por
    // debajo del umbral.
    let s = b.cells(|i, j| match (i, j) {
        (0..10, _) => [0.5, 0.0, 0.0],
        (15, 4) => [0.25, 0.0, 0.0],
        (15, 15) => [0.009, 0.0, 0.0],
        _ => [0.0; 3],
    });
    b.states(&s, &s);
    b.draw([0.0; 2]);
    for j in [1, 10, 18] {
        assert!(
            near(b.cell(5, j), sample(&WATER, 0.5)),
            "{:?}",
            b.cell(5, j)
        );
        assert!(near(b.cell(9, j), sample(&WATER, 0.5)));
        assert!(near(b.cell(10, j), dry), "agua en una celda seca");
    }
    assert!(near(b.cell(15, 4), sample(&WATER, 0.25)));
    for (i, j) in [(14, 4), (16, 4), (15, 3), (15, 5), (15, 15), (15, 10)] {
        assert!(near(b.cell(i, j), dry), "agua inventada en {i},{j}");
    }
    // El umbral es del usuario; una celda sin agua no aparece ni con cero.
    b.style.min_depth = 0.0;
    b.draw([0.0; 2]);
    assert!(near(b.cell(15, 15), sample(&WATER, 0.009)));
    assert!(near(b.cell(15, 10), dry));
}

/// Un centímetro de agua sobre una pendiente se ve entero desde lejos, sin
/// que el fondo asome entre las celdas.
#[test]
fn thin_water_does_not_flicker_from_afar() {
    let Some(mut b) = Bench::new(600) else { return };
    let bed: Vec<f32> = (0..600 * 600)
        .map(|k| 10.0 + (k % 600) as f32 * 0.01 + (k / 600) as f32 * 0.003)
        .collect();
    let g = GridView {
        nx: 600,
        ny: 600,
        dx: 1.0,
        origin: [0.0, 600.0],
        bed: &bed,
    };
    let frame = LocalFrame {
        origin_xy: (0.0, 0.0),
        z_ref: 10.0,
    };
    b.scene
        .set_grid(b.device, b.queue, Some(&g), frame)
        .unwrap();
    let s = b.cells(|_, _| [0.011, 0.0, 0.0]);
    b.states(&s, &s);
    b.camera.pitch = 0.5;
    b.camera.yaw = 0.6;
    b.camera.distance = 1200.0;
    b.draw([0.0; 2]);
    let blue = sample(&WATER, 0.011);
    for j in (30..580).step_by(25) {
        for i in (30..580).step_by(25) {
            let z = bed[j * 600 + i] - 10.0;
            let c = b.at(Vec3::new(i as f32 + 0.5, 599.5 - j as f32, z));
            assert!(
                (0..3).all(|k| (c[k] - blue[k]).abs() < 0.12),
                "{i},{j}: {c:?}"
            );
        }
    }
}

#[test]
fn blends_between_the_two_states() {
    let Some(mut b) = Bench::new(8) else { return };
    let s0 = b.cells(|_, _| [0.2, 1.0, 0.0]);
    let s1 = b.cells(|_, _| [0.6, 0.0, 0.0]);
    let s2 = b.cells(|_, _| [1.0, 0.0, 0.0]);
    b.states(&s0, &s1);
    for (t, h) in [(0.0, 0.2), (0.25, 0.3), (1.0, 0.6)] {
        b.style.blend = t;
        b.draw([0.0; 2]);
        assert!(near(b.cell(4, 4), sample(&WATER, h)), "{t}");
    }
    // Velocidad en vez de tirante.
    b.style.water_color = WaterColor::Speed;
    b.style.blend = 0.25;
    b.draw([0.0; 2]);
    assert!(near(b.cell(4, 4), sample(&WATER, 0.75)));
    // Avanzar: el segundo instante pasa a ser el primero.
    b.style.water_color = WaterColor::Depth;
    let key = b.key + 1;
    let state = |key, cells| State { key, cells };
    // Los datos con una clave ya cargada no se leen de nuevo.
    b.scene
        .set_states(b.queue, state(key, &s0), state(99, &s2))
        .unwrap();
    b.style.blend = 0.5;
    b.draw([0.0; 2]);
    assert!(near(b.cell(4, 4), sample(&WATER, 0.8)));
    // Y volver atrás.
    b.scene
        .set_states(b.queue, state(98, &s0), state(key, &s0))
        .unwrap();
    b.draw([0.0; 2]);
    assert!(near(b.cell(4, 4), sample(&WATER, 0.4)));
}

#[test]
fn rejects_states_of_another_mesh() {
    let Some(mut b) = Bench::new(8) else { return };
    let bad = State {
        key: 1,
        cells: &[[0.0; 4]; 3],
    };
    assert!(b.scene.set_states(b.queue, bad, bad).is_err());
}

#[test]
fn the_model_bed_replaces_the_terrain_only_inside_the_mesh() {
    let Some((device, queue)) = gpu() else { return };
    let mut b = Bench::new(20).unwrap();
    // Terreno 40 × 40 más alto que el fondo, con la malla en el centro.
    let geo = GeoTransform::north_up(0.0, 40.0, 1.0);
    let r = Arc::new(Raster::new(40, 40, geo, None, vec![12.0; 1600]).unwrap());
    let mesh = TerrainMesh::from_raster(&r, 64);
    b.scene.set_terrain(device, queue, &mesh).unwrap();
    let mut bed = vec![10.0; 400];
    bed[10 * 20 + 10] = f32::NAN;
    let g = GridView {
        nx: 20,
        ny: 20,
        dx: 1.0,
        origin: [10.0, 30.0],
        bed: &bed,
    };
    let frame = LocalFrame {
        origin_xy: mesh.origin_xy,
        z_ref: 0.0,
    };
    b.scene.set_grid(device, queue, Some(&g), frame).unwrap();
    b.camera = OrbitCamera::framing(40.0);
    b.camera.yaw = 0.0;
    b.camera.pitch = 89f32.to_radians();
    b.draw([0.0; 2]);
    let (outside, inside) = (
        b.at(Vec3::new(-15.0, 0.0, 0.0)),
        b.at(Vec3::new(-5.0, 0.0, 0.0)),
    );
    assert!(!near(outside, inside));
    // Donde la malla no tiene celda activa sigue viéndose el terreno.
    assert!(near(b.at(Vec3::new(0.5, -0.5, 0.0)), outside));
    b.style.bed = false;
    b.draw([0.0; 2]);
    assert!(near(b.at(Vec3::new(-5.0, 0.0, 0.0)), outside));
}

#[test]
fn buildings_cover_the_ground_and_the_network_shows_through() {
    let Some(mut b) = Bench::new(20) else { return };
    b.draw([0.0; 2]);
    let ground = b.cell(10, 10);
    let v = |x, y| Vertex {
        pos: [x, y, 2.0],
        normal: [0.0, 0.0, 1.0],
    };
    b.scene.set_solids(
        b.device,
        &[
            v(8.0, 8.0),
            v(12.0, 8.0),
            v(12.0, 12.0),
            v(8.0, 8.0),
            v(12.0, 12.0),
            v(8.0, 12.0),
        ],
    );
    let rod = |y: f32, color| Rod {
        a: [2.0, y, -3.0],
        radius: 0.5,
        b: [18.0, y, -3.0],
        min_px: 1.0,
        color,
    };
    b.scene.set_rods(
        b.device,
        Overlay::Network,
        &[rod(4.0, [1.0, 0.0, 0.0, 1.0])],
    );
    b.draw([0.0; 2]);
    assert!(!near(b.cell(10, 9), ground), "falta el edificio");
    let red = b.at(Vec3::new(10.0, 4.0, -3.0));
    assert!(red[0] > 0.5 && red[1] < 0.05, "la red no se ve: {red:?}");
    // Las mismas líneas apoyadas en el terreno sí quedan tapadas por él.
    b.scene.set_rods(b.device, Overlay::Network, &[]);
    b.scene
        .set_rods(b.device, Overlay::Lines, &[rod(4.0, [1.0, 0.0, 0.0, 1.0])]);
    b.draw([0.0; 2]);
    assert!(near(b.at(Vec3::new(10.0, 4.0, -3.0)), ground));
}

#[test]
fn particles_travel_with_the_simulated_time() {
    let Some(mut b) = Bench::new(64) else { return };
    // 1 m/s hacia el este y 0,5 hacia el norte, sólo en la mitad norte.
    let s = b.cells(|_, j| if j < 32 { [0.3, 1.0, 0.5] } else { [0.0; 3] });
    b.states(&s, &s);
    b.style.particles = true;
    if !b.scene.particles_supported() {
        return;
    }
    b.draw([0.0; 2]);
    let before = b.particles();
    let alive = before.iter().filter(|p| p[5] > 0.0).count();
    assert!(alive > PARTICLES as usize * 9 / 10, "{alive}");
    assert!(before.iter().all(|p| p[5] == 0.0 || p[1] < 32.0));
    b.draw([3.0, 0.016]);
    let after = b.particles();
    let mut moved = 0;
    for (p, q) in before.iter().zip(&after) {
        // Las que nacieron o murieron en este cuadro cambian de semilla o vida.
        if p[5] == 0.0 || q[5] != p[5] || q[6].to_bits() != p[6].to_bits() {
            continue;
        }
        moved += 1;
        assert!((q[0] - p[0] - 3.0).abs() < 1e-3, "{p:?} {q:?}");
        assert!((q[1] - p[1] + 1.5).abs() < 1e-3, "{p:?} {q:?}");
    }
    assert!(moved > PARTICLES as usize / 2, "{moved}");
    // En pausa no se mueven.
    b.draw([0.0; 2]);
    let still = b.particles();
    let same = after
        .iter()
        .zip(&still)
        .filter(|(p, q)| p[5] > 0.0 && p[..2] == q[..2])
        .count();
    assert_eq!(same, after.iter().filter(|p| p[5] > 0.0).count());
}

#[test]
fn particle_trails_stay_in_the_water() {
    let Some(mut b) = Bench::new(64) else { return };
    let pool = |i: usize, j: usize| (24..40).contains(&i) && (24..40).contains(&j);
    let s = b.cells(|i, j| {
        if pool(i, j) {
            [0.3, 1.0, 0.0]
        } else {
            [0.0; 3]
        }
    });
    b.states(&s, &s);
    b.draw([0.0; 2]);
    let plain = b.pixels.clone();
    b.style.particles = true;
    b.draw([0.0; 2]);
    let changed = |b: &Bench, i, j| {
        let now = b.cell(i, j);
        let before = Bench::pixel(&plain, b.pixel_of(i, j));
        !near(now, before)
    };
    let mut inside = 0;
    for j in 0..64 {
        for i in 0..64 {
            if pool(i, j) {
                inside += usize::from(changed(&b, i, j));
            } else if !(23..41).contains(&i) || !(23..41).contains(&j) {
                assert!(!changed(&b, i, j), "traza en seco: {i},{j}");
            }
        }
    }
    assert!(inside > 30, "{inside}");
}

#[test]
fn vectors_point_with_the_flow() {
    let Some(mut b) = Bench::new(20) else { return };
    let s = b.cells(|_, _| [0.1, 1.0, 0.0]);
    b.states(&s, &s);
    b.draw([0.0; 2]);
    let plain = b.pixels.clone();
    b.style.vectors = true;
    b.draw([0.0; 2]);
    // Píxeles cambiados respecto del agua sola: las flechas, simétricas en
    // vertical y más anchas en la punta (este).
    let dark = b
        .pixels
        .chunks(4)
        .zip(plain.chunks(4))
        .filter(|(a, b)| (b[2] as i32) - (a[2] as i32) > 100)
        .count();
    assert!(dark > 200, "{dark}");
    let s = b.cells(|_, _| [0.1, 0.0, 0.0]);
    b.states(&s, &s);
    b.draw([0.0; 2]);
    assert_eq!(b.pixels, plain, "agua quieta sin flechas");
}

fn changed(a: &[u8], b: &[u8]) -> usize {
    let far = |(p, q): &(&[u8], &[u8])| p.iter().zip(*q).any(|(p, q)| p.abs_diff(*q) > 6);
    a.chunks(4).zip(b.chunks(4)).filter(far).count()
}

#[test]
fn real_water_stays_in_wet_cells() {
    let Some(mut b) = Bench::new(20) else { return };
    b.draw([0.0; 2]);
    let dry = b.pixels.clone();
    let s = b.cells(|i, _| if i < 10 { [0.5, 0.4, 0.0] } else { [0.0; 3] });
    b.states(&s, &s);
    b.style.water_color = WaterColor::Real;
    for clock in [0.0, 0.7, 3599.0] {
        b.style.clock = clock;
        b.draw([0.0; 2]);
        for j in [1, 10, 18] {
            for i in 0..20 {
                let bare = Bench::pixel(&dry, b.pixel_of(i, j));
                assert_eq!(near(b.cell(i, j), bare), i >= 10, "{i},{j} a {clock}");
            }
        }
    }
}

/// El dibujo del agua corre para donde va el agua.
#[test]
fn real_water_runs_with_the_flow() {
    let Some(mut b) = Bench::new(40) else { return };
    b.style.water_color = WaterColor::Real;
    for (u, v, step) in [(1.0, 0.0, [1, 0]), (0.0, 1.0, [0, -1])] {
        let s = b.cells(|_, _| [0.5, u, v]);
        b.states(&s, &s);
        // Lejos del relevo entre las dos copias del dibujo.
        b.style.clock = 10.0 * 1.6 + 0.72;
        b.draw([0.0; 2]);
        let before = b.pixels.clone();
        b.style.clock += 0.12;
        b.draw([0.0; 2]);
        assert!(changed(&before, &b.pixels) > 1000, "el agua no se mueve");
        // Diferencia con el cuadro anterior corrido `n` píxeles.
        let error = |n: i32| {
            let mut sum = 0u32;
            for y in 90..150 {
                for x in 130..190 {
                    let at = |x: i32, y: i32| ((y * SIZE.0 as i32 + x) * 4) as usize;
                    let (p, q) = (at(x, y), at(x - n * step[0], y - n * step[1]));
                    sum += b.pixels[p + 1].abs_diff(before[q + 1]) as u32;
                }
            }
            sum
        };
        let best = (-8..=8).min_by_key(|n| error(*n)).unwrap();
        assert!(best > 0, "corre {best} píxeles con ({u}, {v})");
    }
}

#[test]
fn rain_follows_the_intensity() {
    let Some(mut b) = Bench::new(40) else { return };
    b.camera.pitch = 0.5;
    b.draw([0.0; 2]);
    let clear = b.pixels.clone();
    let mut last = 0;
    for rain in [0.05, 0.3, 0.6, 1.0] {
        b.style.rain = rain;
        b.draw([0.0; 2]);
        let n = changed(&clear, &b.pixels);
        assert!(n > last * 5 / 4 && n > 50, "{n} píxeles con {rain}");
        last = n;
    }
    // Las gotas caen.
    let before = b.pixels.clone();
    b.style.clock = 0.1;
    b.draw([0.0; 2]);
    assert!(changed(&before, &b.pixels) > last / 2);
    b.style.rain = 0.0;
    b.draw([0.0; 2]);
    assert_eq!(b.pixels, clear);
}

/// Medición, no criterio: `cargo test --release -p hs-render -- --ignored --nocapture`.
#[test]
#[ignore = "medición de rendimiento"]
fn million_cells() {
    let Some(mut b) = Bench::new(1000) else {
        return;
    };
    let s: Vec<_> = (0..4)
        .map(|k| b.cells(move |i, j| [((i + j + k) % 100) as f32 / 100.0, 1.0, 0.3]))
        .collect();
    b.style.particles = true;
    b.style.vectors = true;
    b.camera.pitch = 0.7;
    let t = std::time::Instant::now();
    let mut upload = 0.0;
    for k in 0..20 {
        let u = std::time::Instant::now();
        if k % 5 == 0 {
            b.states(&s[k / 5 % 4], &s[(k / 5 + 1) % 4]);
        }
        upload += u.elapsed().as_secs_f64();
        b.draw([0.5, 0.016]);
    }
    println!(
        "1 M de celdas a {SIZE:?}: {:.1} ms por cuadro con lectura, {:.1} ms en subir instantes",
        t.elapsed().as_secs_f64() * 50.0,
        upload * 50.0
    );
}

/// Terreno ondulado de 3000 × 3000 puntos visto a ras: entran varios niveles de
/// detalle y entre ellos no asoma el fondo.
#[test]
fn large_terrain_has_detail_up_close_and_no_cracks() {
    let Some((device, queue)) = gpu() else { return };
    const N: usize = 3000;
    let mut data: Vec<f32> = (0..N * N)
        .map(|k| {
            let (i, j) = ((k % N) as f32, (k / N) as f32);
            100.0 + 6.0 * (i * 0.05).sin() + 6.0 * (j * 0.037).cos() + 2.0 * (i * 0.9 + j).sin()
        })
        .collect();
    // Un pozo sin dato de 40 m y una torre de una sola celda.
    for j in 1500..1540 {
        data[j * N + 1500..][..40].fill(f32::NAN);
    }
    let tower = 1450 * N + 1451;
    data[tower] = 160.0;
    let geo = GeoTransform::north_up(0.0, N as f64, 1.0);
    let mut r = Raster::new(N, N, geo, None, data).unwrap();
    let mesh = TerrainMesh::from_raster(&Arc::new(r.clone()), 8192);
    assert_eq!(mesh.step, 1);
    let mut scene = Scene::new(device, queue);
    scene.set_terrain(device, queue, &mesh).unwrap();
    let style = Style {
        background: [1.0, 0.0, 1.0],
        ..Style::default()
    };
    let draw = |scene: &mut Scene, c: &OrbitCamera| {
        scene.render(device, queue, SIZE, c, &style, [0.0; 2]);
        scene.read_pixels(device, queue).unwrap().1
    };
    let empty = |p: &[u8]| p[0] > 200 && p[1] < 60 && p[2] > 200;
    let mut c = OrbitCamera::framing(N as f32);
    c.target = Vec3::new(300.0, 300.0, 10.0);
    for (pitch, distance) in [(0.35, 150.0), (0.6, 500.0), (1.2, 900.0), (0.45, 900.0)] {
        for yaw in [0.0, 0.8, 2.0, 4.0] {
            (c.pitch, c.distance, c.yaw) = (pitch, distance, yaw);
            let px = draw(&mut scene, &c);
            // Por debajo del horizonte, todo es terreno.
            let vp = c.view_proj(SIZE.0 as f32 / SIZE.1 as f32).inverse();
            for (k, p) in px.chunks_exact(4).enumerate() {
                let (x, y) = (k as u32 % SIZE.0, k as u32 / SIZE.0);
                let ndc = |a: u32, n: u32| (a as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                let at = |z| vp.project_point3(Vec3::new(ndc(x, SIZE.0), -ndc(y, SIZE.1), z));
                let (a, b) = (at(0.0), at(1.0));
                let hit = a + (b - a) * (a.z / (a.z - b.z));
                let hole = hit.x.abs() < 130.0 && hit.y.abs() < 130.0;
                if a.z > b.z && hit.x.abs().max(hit.y.abs()) < 1400.0 && !hole {
                    assert!(!empty(p), "grieta en {x},{y} con {pitch} {distance} {yaw}");
                }
            }
        }
    }
    // El pozo se ve vacío.
    c.target = Vec3::new(20.0, -20.0, 0.0);
    (c.pitch, c.distance, c.yaw) = (89f32.to_radians(), 200.0, 0.0);
    let px = draw(&mut scene, &c);
    let mid = (SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) as usize * 4;
    assert!(empty(&px[mid..]));
    assert!(!empty(&px[..4]));
    // La torre de una celda se ve de cerca, y sólo donde está.
    c.target = Vec3::new(-48.5, 49.5, 40.0);
    (c.pitch, c.distance, c.yaw) = (5f32.to_radians(), 60.0, 0.0);
    let px = draw(&mut scene, &c);
    // Otra celda conserva el rango de cotas, que da los colores.
    r.data[tower] = 100.0;
    r.data[0] = 160.0;
    let bare = TerrainMesh::from_raster(&Arc::new(r), 8192);
    scene.set_terrain(device, queue, &bare).unwrap();
    let without = draw(&mut scene, &c);
    assert!(!near(Bench::pixel(&px, mid), Bench::pixel(&without, mid)));
    for side in [mid - 40, mid + 40] {
        assert_eq!(px[side..][..4], without[side..][..4]);
    }
}
