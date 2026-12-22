//! Vista 3D: arma la escena con el terreno, la geometría del proyecto y la
//! corrida que marca la línea de tiempo. El dibujo es de `hs-render`.

use crate::app::{AppState, Level};
use crate::hydro_ui::muted;
use crate::network_ui::{INLET, LINK, NODE, fill_color};
use crate::terrain_ui::{active_raster, placeholder};
use crate::theme;
use eframe::egui::{self, Color32, RichText, Vec2};
use eframe::egui_wgpu;
use hs_gis::Raster;
use hs_model::hydrology::MM_H;
use hs_model::network::{LinkKind, Network, NodeKind};
use hs_model::vector::{FeatureClass, Geometry, VectorLayer, Vertex as Point};
use hs_render::{
    GridView, LocalFrame, OrbitCamera, Overlay, Rod, Scene, State, Style, TerrainMesh, Vertex,
    WaterColor,
};
use hs_report::video::{Legend, Writer, caption};
use hs_simulation::prepare::{layer_to_crs, network_to_crs};
use hs_vector::algo::{point_in_ring, prism};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use uuid::Uuid;

/// Puntos por lado del terreno: 8192 ocupan 256 MB de la placa.
const MAX_SIDE: usize = 8192;
/// Tramos de línea apoyados en el terreno, como máximo.
const MAX_SEGMENTS: usize = 300_000;
const WATER: [f32; 4] = [0.20, 0.55, 0.93, 0.95];

/// De qué está hecha la geometría cargada: si cambia, se rehace.
#[derive(PartialEq)]
struct GeometryKey {
    terrain: Uuid,
    source: Option<u64>,
    revision: u64,
    layers: Vec<Uuid>,
    network: Option<Network>,
    building_height: f32,
}

pub(crate) struct View3d {
    terrain: Option<Uuid>,
    mesh: Option<TerrainMesh>,
    scene: Option<Scene>,
    tex: Option<egui::TextureId>,
    camera: OrbitCamera,
    style: Style,
    /// Corrida y terreno de la malla cargada.
    grid: Option<(u64, Uuid)>,
    geometry: Option<GeometryKey>,
    /// Red en el CRS del terreno, para recolorearla en cada instante.
    network: Option<Network>,
    /// Altura con que se dibujan los edificios (m).
    building_height: f32,
    levels: Option<Vec<f64>>,
    /// Último error informado: no repetirlo en cada cuadro.
    error: Option<String>,
    recording: Option<Recording>,
    /// Mostrar la lluvia de la tormenta.
    rain: bool,
    /// Hora del último cuadro, para el reloj de las animaciones (s).
    drawn_at: f64,
}

/// Tamaño de los videos (píxeles).
const VIDEO: (u32, u32) = (1920, 1080);

/// Video en marcha: un cuadro por instante guardado, con la cámara quieta. Otro
/// hilo los codifica.
struct Recording {
    path: std::path::PathBuf,
    /// Corrida que se graba: si se elige otra, se corta.
    source: Option<std::path::PathBuf>,
    next: usize,
    total: usize,
    style: Style,
    camera: OrbitCamera,
    /// Cuadros por segundo.
    rate: f64,
    /// Cuadro sin rotular, texto y escala. `None` al terminar de mandar.
    frames: Option<SyncSender<Shot>>,
    result: Receiver<Result<(), String>>,
}

struct Shot {
    rgba: Vec<u8>,
    text: String,
    legend: Option<Legend>,
}

impl Default for View3d {
    fn default() -> Self {
        Self {
            terrain: None,
            mesh: None,
            scene: None,
            tex: None,
            camera: OrbitCamera::framing(100.0),
            style: Style {
                water_color: WaterColor::Real,
                ..Style::default()
            },
            grid: None,
            geometry: None,
            network: None,
            building_height: 4.0,
            levels: None,
            error: None,
            recording: None,
            rain: true,
            drawn_at: 0.0,
        }
    }
}

impl View3d {
    /// Olvida los datos del proyecto; la textura y los gustos se conservan.
    pub(crate) fn reset(&mut self) {
        *self = Self {
            scene: self.scene.take(),
            tex: self.tex,
            style: self.style,
            building_height: self.building_height,
            rain: self.rain,
            ..Self::default()
        };
    }
}

fn rgba(c: Color32, alpha: f32) -> [f32; 4] {
    let [r, g, b, _] = c.to_array().map(|v| v as f32 / 255.0);
    [r, g, b, alpha]
}

/// Cota del suelo: el fondo del modelo si hay corrida, si no el terreno.
struct Ground<'a> {
    terrain: &'a Raster,
    bed: Option<&'a Raster>,
}

impl Ground<'_> {
    fn at(&self, p: [f64; 2]) -> Option<f64> {
        self.bed
            .and_then(|b| b.sample_bilinear(p[0], p[1]))
            .or_else(|| self.terrain.sample_bilinear(p[0], p[1]))
    }
}

/// Líneas de una capa apoyadas en el suelo. Los tramos sin cota se omiten.
fn draped(l: &VectorLayer, g: &Ground, frame: LocalFrame, skip_buildings: bool) -> Vec<Rod> {
    let step = 2.0 * g.terrain.cell_size();
    let mut out = Vec::new();
    let mut line = |a: Point, b: Point, color: [f32; 4]| {
        let d = (b[0] - a[0]).hypot(b[1] - a[1]);
        let n = (d / step).ceil().clamp(1.0, 5000.0) as usize;
        let at = |k: usize| {
            let t = k as f64 / n as f64;
            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            g.at(p).map(|z| frame.local(p, z))
        };
        let mut last = at(0);
        for k in 1..=n {
            let next = at(k);
            if let (Some(a), Some(b)) = (last, next)
                && out.len() < MAX_SEGMENTS
            {
                out.push(Rod {
                    a,
                    // Para una línea, cuánto se adelanta al suelo.
                    radius: step as f32,
                    b,
                    min_px: 0.9,
                    color,
                });
            }
            last = next;
        }
    };
    for f in &l.features {
        if skip_buildings && f.class == FeatureClass::Building {
            continue;
        }
        let color = rgba(crate::vector_ui::class_color(f.class), 1.0);
        match &f.geometry {
            Geometry::Point(_) => {}
            Geometry::LineString(v) => v.windows(2).for_each(|w| line(w[0], w[1], color)),
            Geometry::Polygon { exterior, holes } => {
                for r in std::iter::once(exterior).chain(holes) {
                    for k in 0..r.len() {
                        line(r[k], r[(k + 1) % r.len()], color);
                    }
                }
            }
        }
    }
    out
}

/// Prisma desde el punto más bajo del contorno hasta `height` más arriba, o
/// hasta el terreno si éste ya incluye el edificio. La altura es sólo de
/// dibujo: el modelo bloquea la celda entera.
fn building(g: &Geometry, ground: &Ground, frame: LocalFrame, height: f64) -> Vec<Vertex> {
    let Geometry::Polygon { exterior, holes } = g else {
        return Vec::new();
    };
    let z: Vec<f64> = exterior
        .iter()
        .filter_map(|p| ground.at([p[0], p[1]]))
        .collect();
    let Some(low) = z.iter().copied().reduce(f64::min) else {
        return Vec::new();
    };
    // Cota mayor dentro de la planta.
    let b = g.bounds().expect("polígono con vértices");
    let mut high = z.iter().copied().fold(low, f64::max);
    for k in 0..100 {
        let at = |lo: f64, hi: f64, i: usize| lo + (hi - lo) * (i as f64 + 0.5) / 10.0;
        let p = [at(b[0], b[2], k % 10), at(b[1], b[3], k / 10)];
        if point_in_ring(p, exterior)
            && let Some(z) = ground.terrain.sample_bilinear(p[0], p[1])
        {
            high = high.max(z);
        }
    }
    prism(exterior, holes, low, (low + height).max(high + 0.05))
        .into_iter()
        .map(|(p, normal)| Vertex {
            pos: frame.local([p[0], p[1]], p[2]),
            normal,
        })
        .collect()
}

/// Conductos, cámaras, descargas y sumideros. Con niveles, coloreados según
/// el instante mostrado; en el orden de los nodos.
fn network_rods(
    n: &Network,
    levels: Option<&[f64]>,
    frame: LocalFrame,
    ground: impl Fn([f64; 2]) -> Option<f64>,
) -> Vec<Rod> {
    let level = |k: usize| {
        levels
            .and_then(|l| l.get(k))
            .copied()
            .filter(|z| z.is_finite())
    };
    let index: std::collections::HashMap<u32, usize> =
        n.nodes.iter().enumerate().map(|(k, q)| (q.id, k)).collect();
    let find = |id: u32| index.get(&id).copied();
    let rod = |a: [f32; 3], b: [f32; 3], radius: f64, min_px: f32, color| Rod {
        a,
        b,
        radius: radius as f32,
        min_px,
        color,
    };
    let mut out = Vec::new();
    for l in &n.links {
        let (Some(i), Some(j)) = (find(l.from), find(l.to)) else {
            continue;
        };
        let (a, b) = (&n.nodes[i], &n.nodes[j]);
        let (height, offsets) = match &l.kind {
            LinkKind::Conduit(c) => (c.section.height(), c.offsets),
            _ => (0.2, [0.0; 2]),
        };
        let conduit = matches!(l.kind, LinkKind::Conduit(_));
        // Llenado medio según el nivel en los dos extremos.
        let fill = |k: usize, z: f64| level(k).map(|h| ((h - z) / height).clamp(0.0, 1.0));
        let (za, zb) = (a.invert + offsets[0], b.invert + offsets[1]);
        let color = match (fill(i, za), fill(j, zb)) {
            (Some(p), Some(q)) if conduit => fill_color(0.5 * (p + q)),
            _ => LINK,
        };
        out.push(rod(
            frame.local(a.position, za + 0.5 * height),
            frame.local(b.position, zb + 0.5 * height),
            0.5 * height,
            1.6,
            rgba(color, 0.9),
        ));
    }
    for i in &n.inlets {
        let Some(z) = ground(i.position) else {
            continue;
        };
        if let Some(k) = find(i.node) {
            let q = &n.nodes[k];
            let to = q.rim().unwrap_or(q.invert) - 0.5;
            out.push(rod(
                frame.local(i.position, z - 0.5),
                frame.local(q.position, to.max(q.invert)),
                0.05,
                0.6,
                rgba(INLET, 0.6),
            ));
        }
        out.push(rod(
            frame.local(i.position, z - 0.5),
            frame.local(i.position, z),
            0.3,
            2.5,
            rgba(INLET, 0.95),
        ));
    }
    // Las paredes, traslúcidas, al final.
    let mut shells = Vec::new();
    for (k, q) in n.nodes.iter().enumerate() {
        let at = |z: f64| frame.local(q.position, z);
        let Some(rim) = q.rim() else {
            out.push(rod(
                at(q.invert),
                at(q.invert + 0.6),
                0.4,
                3.0,
                rgba(NODE, 0.95),
            ));
            continue;
        };
        let area = match &q.kind {
            NodeKind::Basin { .. } => q.area_at(rim - q.invert),
            _ => q.area_at(0.0),
        };
        let r = (area / std::f64::consts::PI).sqrt();
        let z = level(k);
        if let Some(z) = z.filter(|z| *z > q.invert + 1e-3) {
            out.push(rod(at(q.invert), at(z.min(rim)), 0.85 * r, 2.6, WATER));
        }
        let color = match z {
            Some(z) if z >= rim => theme::ERROR,
            _ => NODE,
        };
        shells.push(rod(at(q.invert), at(rim), r, 3.6, rgba(color, 0.4)));
    }
    out.extend(shells);
    out
}

/// Agua o lluvia que se mueven solas en este cuadro.
fn animated(s: &Style, water: bool) -> bool {
    s.rain > 0.0 || water && s.water && s.water_color == WaterColor::Real
}

/// Tiempo y, si llueve o va a llover, la intensidad de la tormenta.
fn weather(time: f64, rain: Option<[f64; 2]>) -> String {
    let mut text = format!("{:.1} min", time / 60.0);
    if let Some(r) = rain {
        let [now, peak] = r.map(|i| i / MM_H);
        text += &format!(" · Lluvia {now:.0} mm/h (pico {peak:.0})");
    }
    text
}

fn toolbar(app: &mut AppState, ui: &mut egui::Ui) {
    let run = app.playback.scene().is_some();
    let storm = app.playback.rain().is_some();
    let v = &mut app.view3d;
    let s = &mut v.style;
    ui.horizontal_wrapped(|ui| {
        ui.label("Exageración vertical");
        ui.add(
            egui::DragValue::new(&mut s.vertical_exaggeration)
                .range(0.1..=50.0)
                .speed(0.05)
                .suffix("×"),
        );
        ui.label("Curvas cada");
        ui.add(
            egui::DragValue::new(&mut s.contour_interval)
                .range(0.0..=1000.0)
                .speed(0.05)
                .suffix(" m"),
        );
        if ui.button("Encuadrar").clicked() {
            v.terrain = None;
        }
        ui.separator();
        ui.checkbox(&mut s.network, "Red");
        ui.checkbox(&mut s.lines, "Geometría");
        ui.checkbox(&mut s.buildings, "Edificios");
        ui.add(
            egui::DragValue::new(&mut v.building_height)
                .range(0.0..=300.0)
                .speed(0.1)
                .suffix(" m"),
        )
        .on_hover_text("Altura sólo de dibujo: el modelo bloquea la celda entera.");
    });
    if !run {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut s.water, "Agua");
        ui.add_enabled_ui(s.water, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.water_color, WaterColor::Real, "Real")
                    .on_hover_text(
                        "Agua corriendo en la dirección calculada, más rápido donde hay más velocidad. Es un efecto visual: para leer valores usá Tirante o Velocidad.",
                    );
                ui.selectable_value(&mut s.water_color, WaterColor::Depth, "Tirante");
                ui.selectable_value(&mut s.water_color, WaterColor::Speed, "Velocidad");
                ui.spacing_mut().slider_width = 70.0;
                ui.add(egui::Slider::new(&mut s.opacity, 0.2..=1.0).show_value(false))
                    .on_hover_text("Opacidad del agua");
                ui.separator();
                ui.checkbox(&mut s.vectors, "Flechas");
                ui.checkbox(&mut s.particles, "Partículas").on_hover_text(
                    "Trazadores que avanzan con la velocidad del agua durante la reproducción.",
                );
            });
        });
        ui.add_enabled(storm, egui::Checkbox::new(&mut v.rain, "Lluvia"))
            .on_hover_text(
                "Más o menos intensa según la tormenta de la corrida; la más fuerte es la del pico. Es un efecto visual.",
            )
            .on_disabled_hover_text("La corrida no tiene lluvia.");
        ui.separator();
        ui.checkbox(&mut s.bed, "Fondo del modelo").on_hover_text(
            "Cota por celda que usa el cálculo. Sin tildar se ve el terreno importado.",
        );
    });
}

/// Actualiza lo que cambió desde el cuadro anterior.
fn sync(app: &mut AppState, rs: &egui_wgpu::RenderState, id: Uuid, terrain: &Arc<Raster>) {
    let mut errors: Vec<String> = Vec::new();
    let (device, queue) = (&rs.device, &rs.queue);
    let v = &mut app.view3d;
    let scene = v.scene.get_or_insert_with(|| Scene::new(device, queue));
    if v.terrain != Some(id) || v.mesh.is_none() {
        if v.mesh.is_none() || v.geometry.as_ref().is_none_or(|g| g.terrain != id) {
            let m = TerrainMesh::from_raster(terrain, Scene::max_side(device).min(MAX_SIDE));
            if let Err(e) = scene.set_terrain(device, queue, &m) {
                errors.push(e.to_string());
            }
            v.mesh = Some(m);
        }
        if let Some(m) = &v.mesh {
            v.camera = OrbitCamera::framing(m.extent);
            v.camera.target.z = (m.z_range * 0.5) as f32;
        }
        v.terrain = Some(id);
    }
    let Some(frame) = v.mesh.as_ref().map(|m| m.frame()) else {
        return;
    };

    let run = app.playback.scene();
    let grid = run.map(|(s, _)| (s, id));
    if v.grid != grid {
        v.grid = grid;
        let view = run.map(|(_, r)| GridView {
            nx: r.bed.width,
            ny: r.bed.height,
            dx: r.bed.cell_size(),
            origin: [r.bed.geo.x0, r.bed.geo.y0],
            bed: &r.bed.data,
        });
        if let Err(e) = scene.set_grid(device, queue, view.as_ref(), frame) {
            errors.push(e.to_string());
        }
    }

    // Geometría: la de la corrida si la hay, tal como se simuló.
    let (revision, layers) = crate::vector_ui::visible(app);
    let network = match run {
        Some((_, r)) if r.network.is_some() => r
            .network
            .as_ref()
            .filter(|_| !crate::network_ui::is_hidden(app)),
        _ => crate::network_ui::visible(app),
    };
    let ground = Ground {
        terrain,
        bed: run.map(|(_, r)| &r.bed),
    };
    let v = &app.view3d;
    let same = v.geometry.as_ref().is_some_and(|g| {
        g.terrain == id
            && g.source == run.map(|r| r.0)
            && g.revision == revision
            && g.layers.iter().eq(layers.iter().map(|l| &l.id))
            && g.network.as_ref() == network
            && g.building_height == v.building_height
    });
    let levels = run
        .filter(|(_, r)| r.network.is_some())
        .and_then(|_| app.playback.node_levels());
    let mut update = None;
    if !same {
        let (mut lines, mut solids) = (Vec::new(), Vec::new());
        let height = v.building_height as f64;
        let mut moved = None;
        if let Some(crs) = &terrain.crs {
            for l in &layers {
                match layer_to_crs(l, crs, &mut Vec::new()) {
                    Ok(l) => {
                        lines.extend(draped(&l, &ground, frame, true));
                        if run.is_none() {
                            for f in l
                                .features
                                .iter()
                                .filter(|f| f.class == FeatureClass::Building)
                            {
                                solids.extend(building(&f.geometry, &ground, frame, height));
                            }
                        }
                    }
                    Err(e) => errors.push(e.to_string()),
                }
            }
            match network.map(|n| network_to_crs(n, crs, &mut Vec::new())) {
                Some(Ok(n)) => moved = Some(n),
                Some(Err(e)) => errors.push(e.to_string()),
                None => {}
            }
        }
        if let Some((_, r)) = run {
            for b in &r.buildings {
                solids.extend(building(b, &ground, frame, height));
            }
        }
        lines.truncate(MAX_SEGMENTS);
        let key = GeometryKey {
            terrain: id,
            source: run.map(|r| r.0),
            revision,
            layers: layers.iter().map(|l| l.id).collect(),
            network: network.cloned(),
            building_height: v.building_height,
        };
        update = Some((key, lines, solids, moved));
    }
    let recolor = update.is_some() || v.levels != levels;
    let rods = recolor.then(|| {
        let n = match &update {
            Some(u) => u.3.as_ref(),
            None => v.network.as_ref(),
        };
        n.map_or(Vec::new(), |n| {
            network_rods(n, levels.as_deref(), frame, |p| ground.at(p))
        })
    });
    let view = app.playback.view();
    let rain = app.playback.rain();
    let min_depth = crate::surface_ui::min_depth(app);

    let v = &mut app.view3d;
    v.style.rain = rain
        .filter(|_| v.rain)
        .map_or(0.0, |[now, peak]| (now / peak) as f32);
    let Some(scene) = &mut v.scene else { return };
    if let Some((key, lines, solids, network)) = update {
        scene.set_rods(device, Overlay::Lines, &lines);
        scene.set_solids(device, &solids);
        v.geometry = Some(key);
        v.network = network;
    }
    if let Some(r) = rods {
        scene.set_rods(device, Overlay::Network, &r);
        v.levels = levels;
    }
    if let Some(w) = view
        && scene.has_grid()
        && v.grid.is_some_and(|g| g.0 == w.source)
    {
        let state =
            |f: &(usize, Arc<hs_simulation::Snapshot>)| (w.source << 32 | f.0 as u64, f.1.clone());
        let (a, b) = (state(&w.a), state(&w.b));
        let r = scene.set_states(
            queue,
            State {
                key: a.0,
                cells: &a.1.cells,
            },
            State {
                key: b.0,
                cells: &b.1.cells,
            },
        );
        if let Err(e) = r {
            errors.push(e.to_string());
        }
        v.style.blend = w.blend;
        v.style.speed_top = w.tops[1] as f32;
        v.style.water_top = w.tops[usize::from(v.style.water_color == WaterColor::Speed)] as f32;
        v.style.min_depth = min_depth as f32;
    }
    for e in errors {
        if app.view3d.error.as_ref() != Some(&e) {
            app.push_log(Level::Error, format!("Vista 3D: {e}"));
            app.view3d.error = Some(e);
        }
    }
}

/// Cuadros hechos y totales del video en marcha.
pub(crate) fn recording(app: &AppState) -> Option<(usize, usize)> {
    app.view3d.recording.as_ref().map(|r| (r.next, r.total))
}

pub(crate) fn cancel_recording(app: &mut AppState) {
    if app.view3d.recording.take().is_some() {
        app.push_log(Level::Info, "Video de la Vista 3D cancelado.");
    }
}

pub(crate) fn start_recording(app: &mut AppState, path: std::path::PathBuf, rate: f64) {
    let total = app.playback.count();
    if total == 0 || app.playback.is_live() {
        app.push_log(
            Level::Error,
            "Para grabar la Vista 3D elegí una corrida terminada.",
        );
        return;
    }
    // Dos en espera: la placa no se adelanta y la memoria queda acotada.
    let (tx, shots) = std::sync::mpsc::sync_channel::<Shot>(2);
    let (done, result) = std::sync::mpsc::channel();
    let to = path.clone();
    std::thread::spawn(move || {
        let write = || {
            let size = [VIDEO.0, VIDEO.1];
            let mut w = Writer::create(&to, size, rate)?;
            let mut n = 0;
            for mut s in shots {
                caption(&mut s.rgba, size, &s.text, s.legend.as_ref())?;
                w.frame(&s.rgba)?;
                n += 1;
            }
            // Si se canceló, soltarlo borra lo escrito.
            if n == total { w.finish() } else { Ok(()) }
        };
        let _ = done.send(write().map_err(|e| e.to_string()));
    });
    let v = &mut app.view3d;
    v.recording = Some(Recording {
        path,
        source: app.playback.directory().cloned(),
        next: 0,
        total,
        style: Style {
            particles: false,
            ..v.style
        },
        camera: v.camera,
        rate,
        frames: Some(tx),
        result,
    });
}

/// Avanza el video un cuadro, si el instante que toca ya se leyó.
pub(crate) fn record(app: &mut AppState, ctx: &egui::Context, rs: Option<&egui_wgpu::RenderState>) {
    let Some(r) = &app.view3d.recording else {
        return;
    };
    ctx.request_repaint();
    let end = match r.result.try_recv() {
        Ok(e) => Some(e),
        Err(TryRecvError::Disconnected) => Some(Err("el codificador se interrumpió".into())),
        Err(TryRecvError::Empty) => None,
    };
    let k = r.next;
    if let Some(e) = end {
        let path = r.path.display().to_string();
        app.view3d.recording = None;
        match e {
            Ok(()) => app.push_log(Level::Info, format!("Video de la Vista 3D: {path}")),
            Err(e) => app.push_log(Level::Error, format!("Video de la Vista 3D: {e}")),
        }
        return;
    }
    if r.frames.is_none() {
        // Falta que termine de codificar.
        return;
    }
    let (Some(rs), Some((id, terrain))) = (rs, active_raster(app)) else {
        app.view3d.recording = None;
        app.push_log(
            Level::Error,
            "Video de la Vista 3D: falta el terreno o la placa de video.",
        );
        return;
    };
    if app.playback.directory() != r.source.as_ref()
        || app.playback.unreadable(k)
        || app.playback.count() <= k
    {
        app.view3d.recording = None;
        app.push_log(
            Level::Error,
            format!("Video de la Vista 3D: no se pudo leer el instante {k}."),
        );
        return;
    }
    app.playback.go(k);
    let ready = app.playback.scene().is_some()
        && app
            .playback
            .view()
            .is_some_and(|v| v.a.0 == k && v.blend == 0.0);
    if !ready {
        return;
    }
    sync(app, rs, id, &terrain);
    let time = app.playback.frame_time(k).unwrap_or(0.0);
    let rain = app.playback.rain();
    let v = &mut app.view3d;
    let (Some(scene), Some(r)) = (&mut v.scene, &mut v.recording) else {
        return;
    };
    // `sync` ajusta la escala de color de la vista: es la misma en el video.
    let style = Style {
        blend: 0.0,
        speed_top: v.style.speed_top,
        water_top: v.style.water_top,
        min_depth: v.style.min_depth,
        rain: v.style.rain,
        clock: (k as f64 / r.rate) as f32,
        ..r.style
    };
    scene.render(&rs.device, &rs.queue, VIDEO, &r.camera, &style, [0.0; 2]);
    let shot = scene
        .read_pixels(&rs.device, &rs.queue)
        .map(|(_, rgba)| Shot {
            rgba,
            text: match rain.filter(|_| style.rain > 0.0) {
                Some([now, _]) => format!(
                    "{} · Lluvia {:.0} mm/h",
                    hs_report::video::clock(time),
                    now / MM_H
                ),
                None => hs_report::video::clock(time),
            },
            legend: (style.water && style.water_color != WaterColor::Real).then(|| Legend {
                title: match style.water_color {
                    WaterColor::Speed => "Velocidad [m/s]".into(),
                    _ => "Tirante [m]".into(),
                },
                top: style.water_top as f64,
                color: |t| hs_render::colormap::sample(&hs_render::colormap::WATER, t),
            }),
        });
    match shot {
        Ok(s) => {
            // Si el otro hilo falló, el motivo llega por `result`.
            if let Some(tx) = &r.frames
                && tx.send(s).is_ok()
            {
                r.next += 1;
            }
            if r.next == r.total {
                r.frames = None;
            }
        }
        Err(e) => {
            v.recording = None;
            app.push_log(Level::Error, format!("Video de la Vista 3D: {e}"));
        }
    }
}

pub(crate) fn view(app: &mut AppState, ui: &mut egui::Ui, rs: Option<&egui_wgpu::RenderState>) {
    if placeholder(app, ui) {
        return;
    }
    if let Some((done, total)) = recording(app) {
        // La textura de la escena está ocupada con el video.
        ui.label(format!("Grabando video: {done} de {total} instantes."));
        ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage());
        if ui.button("Cancelar").clicked() {
            cancel_recording(app);
        }
        return;
    }
    let Some(rs) = rs else {
        ui.label(
            RichText::new("Vista 3D no disponible: no hay dispositivo gráfico wgpu.")
                .color(theme::ERROR),
        );
        return;
    };
    let (id, terrain) = active_raster(app).expect("verificado");
    toolbar(app, ui);
    sync(app, rs, id, &terrain);

    let running = crate::surface_ui::running(app);
    let v = &mut app.view3d;
    let (Some(mesh), Some(scene)) = (&v.mesh, &mut v.scene) else {
        return;
    };
    if mesh.step > 1 {
        ui.label(muted(format!(
            "Terreno dibujado con 1 de cada {} celdas como máximo; el fondo del modelo, completo.",
            mesh.step
        )));
    }
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    if resp.dragged_by(egui::PointerButton::Primary) {
        let d = resp.drag_delta();
        v.camera.orbit(-d.x * 0.008, d.y * 0.008);
    }
    if resp.dragged_by(egui::PointerButton::Secondary)
        || resp.dragged_by(egui::PointerButton::Middle)
    {
        let d = resp.drag_delta();
        v.camera.pan(d.x, d.y, rect.height());
    }
    if resp.hovered() {
        let s = ui.input(|i| i.smooth_scroll_delta.y);
        if s != 0.0 {
            v.camera.zoom((-s * 0.002).exp());
        }
    }
    if app.playback.jumped {
        scene.restart_particles(&rs.queue);
    }
    // El agua y la lluvia se mueven también en pausa, a 30 cuadros por segundo.
    // Mientras se calcula una corrida no: le quitaría la placa.
    let now = ui.input(|i| i.time);
    let real = (now - v.drawn_at).clamp(0.0, 0.1);
    v.drawn_at = now;
    v.style.clock = ((v.style.clock as f64 + real) % 3600.0) as f32;
    if animated(&v.style, scene.has_grid()) && !running {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
    // En vivo no hay reproducción: los trazadores quedarían quietos.
    let style = Style {
        particles: v.style.particles && !app.playback.is_live(),
        ..v.style
    };
    let ppp = ui.ctx().pixels_per_point();
    let px = ((rect.width() * ppp) as u32, (rect.height() * ppp) as u32);
    let (view, recreated) = scene.render(
        &rs.device,
        &rs.queue,
        px,
        &v.camera,
        &style,
        app.playback.step,
    );
    let linear = eframe::wgpu::FilterMode::Linear;
    let mut renderer = rs.renderer.write();
    let tex = match v.tex {
        Some(t) => {
            if recreated {
                renderer.update_egui_texture_from_wgpu_texture(&rs.device, view, linear, t);
            }
            t
        }
        None => *v
            .tex
            .insert(renderer.register_native_texture(&rs.device, view, linear)),
    };
    drop(renderer);
    let painter = ui.painter_at(rect);
    painter.image(
        tex,
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );

    let ex = v.style.vertical_exaggeration;
    let mut camera = v.camera;
    camera.target.z *= ex;
    let aspect = rect.width() / rect.height().max(1.0);
    let pick = |p: egui::Pos2| {
        let nx = (p.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (p.y - rect.top()) / rect.height() * 2.0;
        let (o, d) = camera.ray(nx, ny, aspect);
        mesh.pick(o, d, ex).map(|p| mesh.to_world(p))
    };
    let hover = resp.hover_pos().and_then(pick);
    let clicked = resp
        .clicked()
        .then(|| resp.interact_pointer_pos().and_then(pick))
        .flatten();
    // Marca del punto consultado.
    if let Some(q) = &app.playback.probe
        && let Some(z) = terrain.sample_bilinear(q.at[0], q.at[1])
    {
        let [x, y, z] = mesh.frame().local(q.at, z);
        let c = camera
            .view_proj(aspect)
            .project_point3([x, y, z * ex].into());
        if (0.0..1.0).contains(&c.z) {
            let at =
                rect.center() + Vec2::new(c.x * 0.5 * rect.width(), -c.y * 0.5 * rect.height());
            painter.circle(
                at,
                5.0,
                Color32::WHITE,
                egui::Stroke::new(2.0, Color32::BLACK),
            );
        }
    }
    let network = v.levels.is_some() && style.network;
    if let Some((x, y, _)) = hover {
        readout(app, &painter, rect, &terrain, [x, y]);
    }
    if let Some((x, y, _)) = clicked {
        app.playback.ask([x, y]);
    }
    if style.water
        && style.water_color != WaterColor::Real
        && let Some(w) = app.playback.view()
    {
        let time = app.playback.time / 60.0;
        let title = match style.water_color {
            WaterColor::Speed => format!("Velocidad [m/s] · {time:.1} min"),
            _ => format!("Tirante [m] · {time:.1} min"),
        };
        let speed = usize::from(style.water_color == WaterColor::Speed);
        crate::surface_ui::scale(&painter, rect, title, w.tops[speed]);
    }
    if app.playback.scene().is_some() {
        let text = weather(app.playback.time, app.playback.rain());
        let font = egui::FontId::proportional(13.0);
        let g = painter.layout_no_wrap(text, font, Color32::from_gray(235));
        // A la izquierda, salvo que ahí esté la referencia de la red.
        let at = if network {
            rect.center_top() + Vec2::new(-0.5 * g.size().x, 14.0)
        } else {
            rect.left_top() + Vec2::splat(14.0)
        };
        let bg = egui::Rect::from_min_size(at, g.size()).expand(6.0);
        painter.rect_filled(bg, 2.0, Color32::from_black_alpha(170));
        painter.galley(at, g, Color32::WHITE);
    }
    if network {
        let title = format!("Red a los {:.1} min", app.playback.time / 60.0);
        crate::network_ui::legend(&painter, rect, &title);
    }
    if !resp.hovered() {
        painter.text(
            rect.right_top() + Vec2::new(-8.0, 8.0),
            egui::Align2::RIGHT_TOP,
            "Izq: orbitar · Der/medio: desplazar · Rueda: zoom · Clic: consultar",
            egui::FontId::proportional(11.0),
            Color32::from_gray(200),
        );
    }
}

/// Coordenadas, cota y agua bajo el cursor. La cota sale del terreno completo
/// y el agua del instante guardado, sin interpolar.
fn readout(
    app: &AppState,
    painter: &egui::Painter,
    rect: egui::Rect,
    terrain: &Raster,
    p: [f64; 2],
) {
    let z = terrain
        .sample_bilinear(p[0], p[1])
        .map_or("sin dato".into(), |z| format!("{z:.3} m"));
    let mut text = format!("X {:.2}   Y {:.2}   Z {z}", p[0], p[1]);
    if let (Some((_, s)), Some(w)) = (app.playback.scene(), app.playback.view()) {
        let (c, r) = s.bed.geo.world_to_pixel(p[0], p[1]);
        let snapshot = &w.a.1;
        if c >= 0.0 && r >= 0.0 && c < snapshot.width as f64 && r < snapshot.height as f64 {
            let q = snapshot.cells[r as usize * snapshot.width + c as usize];
            if q[0] as f64 >= crate::surface_ui::min_depth(app) {
                let t = app.playback.frame_time(w.a.0).unwrap_or(0.0) / 60.0;
                text = format!(
                    "Tirante {:.3} m   Velocidad {:.2} m/s   ({t:.1} min)   {text}",
                    q[0],
                    q[1].hypot(q[2])
                );
            }
        }
    }
    let galley =
        painter.layout_no_wrap(text, egui::FontId::monospace(12.0), Color32::from_gray(235));
    let at = rect.right_bottom() - Vec2::splat(8.0);
    let bg = egui::Rect::from_min_size(
        at - galley.size() - Vec2::splat(4.0),
        galley.size() + Vec2::splat(8.0),
    );
    painter.rect_filled(bg, 2.0, Color32::from_black_alpha(170));
    painter.galley(bg.min + Vec2::splat(4.0), galley, Color32::WHITE);
}
