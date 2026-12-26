//! Reproducción de una corrida: reloj común de las vistas 2D y 3D, lectura
//! anticipada de instantes en segundo plano y panel de línea de tiempo.
//!
//! El reloj espera a que los instantes estén leídos: nunca saltea resultados.

use crate::app::{AppState, Level};
use crate::hydro_ui::{muted, nice_step};
use crate::theme;
use eframe::egui::{self, Color32, RichText, Stroke};
use hs_simulation::results::{Field, LEVELS_FILE, SERIES_FILE, Table, read_table};
use hs_simulation::{Frames, Run, RunScene, Snapshot, load_scene};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

const MIN: f64 = 60.0;
/// Memoria para instantes leídos.
const BUDGET: usize = 768 << 20;
/// Lecturas simultáneas (cada una lee tres mapas a la vez).
const READERS: usize = 3;
/// Instantes que se leen por adelantado.
const AHEAD: usize = 8;
/// Segundos simulados por segundo real.
const SPEEDS: [f64; 9] = [1.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0];
/// Tirante desde el que una celda cuenta para la escala de color (m).
const SCALE_DEPTH: f32 = 0.01;

/// Instante leído y percentil 99 de tirante y velocidad de lo mojado.
struct Loaded {
    snapshot: Arc<Snapshot>,
    tops: [f64; 2],
}

/// Lo que no cambia con el tiempo.
struct Static {
    scene: RunScene,
    /// Topes de escala de la corrida completa; `None` si está en marcha.
    tops: Option<[f64; 2]>,
}

/// Estado de un punto en cada instante guardado.
type PointSeries = Vec<[f32; 4]>;

enum Message {
    Static(Result<Box<Static>, String>),
    Frame(usize, Result<Loaded, String>),
    Point([f64; 2], usize, Result<Option<PointSeries>, String>),
}

/// Punto consultado.
pub(crate) struct Probe {
    pub(crate) at: [f64; 2],
    series: Option<PointSeries>,
    /// Instantes pedidos, para repetir si la corrida avanza.
    asked: usize,
    outside: bool,
}

/// Datos de la corrida que se reproduce.
struct Source {
    frames: Frames,
    live: bool,
    id: u64,
    fixed: Option<Arc<RunScene>>,
    tops: [f64; 2],
    cache: HashMap<usize, Loaded>,
    pending: HashSet<usize>,
    failed: HashSet<usize>,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    /// Lluvia por fila de la serie (m³ acumulados) y niveles de la red.
    series: Option<Table>,
    levels: Option<Table>,
    /// Instantes que había al leer las tablas.
    tables_at: usize,
}

/// Qué dibujar en este momento.
#[derive(Clone)]
pub(crate) struct View {
    /// Distingue corridas; junto con el índice identifica un instante.
    pub(crate) source: u64,
    pub(crate) a: (usize, Arc<Snapshot>),
    pub(crate) b: (usize, Arc<Snapshot>),
    /// Posición entre los dos.
    pub(crate) blend: f32,
    /// Topes de la escala de tirante y velocidad.
    pub(crate) tops: [f64; 2],
}

pub(crate) struct Playback {
    source: Option<Source>,
    next_id: u64,
    /// Tiempo mostrado (s).
    pub(crate) time: f64,
    playing: bool,
    /// Falta leer para poder avanzar.
    waiting: bool,
    speed: f64,
    /// Transición lineal entre instantes guardados.
    smooth: bool,
    /// Ver la corrida en marcha, siempre en su último instante.
    pub(crate) follow: bool,
    /// Segundos simulados y reales que avanzó en este cuadro.
    pub(crate) step: [f32; 2],
    /// Tiempo del cuadro anterior: si no coincide con el avance, fue un salto.
    before: f64,
    pub(crate) jumped: bool,
    pub(crate) probe: Option<Probe>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            source: None,
            next_id: 1,
            time: 0.0,
            playing: false,
            waiting: false,
            speed: 60.0,
            smooth: true,
            follow: true,
            step: [0.0; 2],
            before: 0.0,
            jumped: false,
            probe: None,
        }
    }
}

/// Percentil 99 de tirante y velocidad en lo mojado.
fn tops(s: &Snapshot) -> [f64; 2] {
    let wet = || s.cells.iter().filter(|c| c[0] >= SCALE_DEPTH);
    [
        percentile(wet().map(|c| c[0]).collect()),
        percentile(wet().map(|c| c[1].hypot(c[2])).collect()),
    ]
}

/// Un pozo aislado no aplasta la escala.
fn percentile(mut v: Vec<f32>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let k = ((v.len() as f64 * 0.99) as usize).min(v.len() - 1);
    *v.select_nth_unstable_by(k, f32::total_cmp).1 as f64
}

fn load_static(dir: &Path, finished: Option<Run>) -> hs_core::HsResult<Static> {
    let scene = load_scene(dir)?;
    let tops = match finished {
        None => None,
        Some(r) => {
            let (h, v) = (r.load(Field::MaxDepth)?, r.load(Field::MaxSpeed)?);
            let wet = |of: &hs_gis::Raster| {
                percentile(
                    h.data
                        .iter()
                        .zip(&of.data)
                        .filter(|(h, _)| **h >= SCALE_DEPTH)
                        .map(|(_, v)| *v)
                        .collect(),
                )
            };
            Some([wet(&h), wet(&v)])
        }
    };
    Ok(Static { scene, tops })
}

impl Source {
    fn new(id: u64, frames: Frames, finished: Option<Run>) -> Self {
        let (tx, rx) = channel();
        let s = Self {
            live: finished.is_none(),
            id,
            fixed: None,
            tops: [0.0; 2],
            cache: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            tx,
            rx,
            series: None,
            levels: None,
            tables_at: 0,
            frames,
        };
        s.read_static(finished);
        s
    }

    fn read_static(&self, finished: Option<Run>) {
        let (tx, dir) = (self.tx.clone(), self.frames.dir.clone());
        std::thread::spawn(move || {
            let r = load_static(&dir, finished).map_err(|e| e.to_string());
            let _ = tx.send(Message::Static(r.map(Box::new)));
        });
    }

    /// Último instante con tiempo ≤ `t`.
    fn index(&self, t: f64) -> usize {
        self.frames
            .times
            .partition_point(|x| *x <= t)
            .saturating_sub(1)
    }

    fn last(&self) -> usize {
        self.frames.times.len().saturating_sub(1)
    }

    fn capacity(&self) -> usize {
        let one = self
            .cache
            .values()
            .next()
            .map_or(1, |l| l.snapshot.cells.len() * 16);
        (BUDGET / one.max(1)).clamp(4, 1024)
    }

    /// Pide lo que se va a mostrar y olvida lo más lejano.
    fn fetch(&mut self, at: usize) {
        let capacity = self.capacity();
        let ahead = AHEAD.min(capacity - 2);
        for k in at..=(at + ahead).min(self.last()) {
            if self.pending.len() >= READERS {
                break;
            }
            if self.cache.contains_key(&k)
                || self.pending.contains(&k)
                || self.failed.contains(&k)
                || k >= self.frames.times.len()
            {
                continue;
            }
            self.pending.insert(k);
            let (tx, frames) = (self.tx.clone(), self.frames.clone());
            std::thread::spawn(move || {
                let r = frames.load(k).map_err(|e| e.to_string()).map(|s| Loaded {
                    tops: tops(&s),
                    snapshot: Arc::new(s),
                });
                let _ = tx.send(Message::Frame(k, r));
            });
        }
        while self.cache.len() > capacity {
            // Lo ya visto pesa el doble que lo que viene.
            let far = |k: usize| if k < at { 2 * (at - k) } else { k - at };
            let Some(k) = self.cache.keys().copied().max_by_key(|k| far(*k)) else {
                break;
            };
            self.cache.remove(&k);
        }
    }

    fn read_tables(&mut self) {
        let n = self.frames.times.len();
        if self.tables_at == n {
            return;
        }
        self.tables_at = n;
        self.series = read_table(&self.frames.dir, SERIES_FILE).ok();
        self.levels = read_table(&self.frames.dir, LEVELS_FILE).ok();
    }
}

fn read_point(s: &Source, at: [f64; 2]) {
    let (tx, frames) = (s.tx.clone(), s.frames.clone());
    std::thread::spawn(move || {
        let r = frames.at(at).map_err(|e| e.to_string());
        let _ = tx.send(Message::Point(at, frames.times.len(), r));
    });
}

pub(crate) fn busy(app: &AppState) -> bool {
    let p = &app.playback;
    p.source.as_ref().is_some_and(|s| {
        !s.pending.is_empty()
            || s.fixed.is_none()
            || p.probe
                .as_ref()
                .is_some_and(|q| q.series.is_none() && !q.outside)
    })
}

/// De punta a punta en alrededor de medio minuto.
fn default_speed(duration: f64) -> f64 {
    let d = |s: f64| (duration / 30.0 / s).max(1e-9).ln().abs();
    SPEEDS
        .into_iter()
        .min_by(|a, b| d(*a).total_cmp(&d(*b)))
        .expect("hay velocidades")
}

/// Qué corrida corresponde mostrar.
fn wanted(app: &AppState) -> Option<(Frames, Option<Run>)> {
    if app.playback.follow
        && let Some(f) = crate::surface_ui::live_frames(app)
    {
        return Some((f, None));
    }
    let r = crate::surface_ui::chosen_run(app)?;
    Some((r.frames(), Some(r.clone())))
}

pub(crate) fn poll(app: &mut AppState, ctx: &egui::Context) {
    app.playback.step = [0.0; 2];
    let Some((frames, finished)) = wanted(app) else {
        app.playback.source = None;
        app.playback.playing = false;
        return;
    };
    let p = &mut app.playback;
    let same = p
        .source
        .as_ref()
        .is_some_and(|s| s.frames.dir == frames.dir);
    if !same {
        let duration = frames.times.last().copied().unwrap_or(0.0);
        p.speed = default_speed(duration);
        p.source = Some(Source::new(p.next_id, frames, finished));
        p.next_id += 1;
        p.playing = false;
        p.time = 0.0;
        p.probe = None;
    } else if let Some(s) = &mut p.source {
        let live = finished.is_none();
        if s.live && !live {
            // Terminó: los topes pasan a ser los de toda la corrida.
            s.live = false;
            s.read_static(finished);
            p.speed = default_speed(frames.times.last().copied().unwrap_or(0.0));
        }
        s.frames = frames;
    }
    let mut errors = Vec::new();
    let Some(s) = p.source.as_mut() else { return };
    s.read_tables();
    while let Ok(m) = s.rx.try_recv() {
        match m {
            Message::Static(Ok(f)) => {
                s.fixed = Some(Arc::new(f.scene));
                if let Some(t) = f.tops {
                    s.tops = t;
                }
            }
            Message::Static(Err(e)) => errors.push(format!("Corrida ilegible: {e}")),
            Message::Frame(k, r) => {
                s.pending.remove(&k);
                match r {
                    Ok(l) => {
                        if s.live {
                            for (a, b) in s.tops.iter_mut().zip(l.tops) {
                                *a = a.max(b);
                            }
                        }
                        s.cache.insert(k, l);
                    }
                    Err(e) => {
                        s.failed.insert(k);
                        errors.push(format!("Instante {k} ilegible: {e}"));
                    }
                }
            }
            Message::Point(at, n, r) => {
                let Some(q) = p.probe.as_mut().filter(|q| q.at == at && q.asked == n) else {
                    continue;
                };
                match r {
                    Ok(Some(v)) => q.series = Some(v),
                    Ok(None) => q.outside = true,
                    Err(e) => {
                        q.outside = true;
                        errors.push(format!("Consulta en el punto: {e}"));
                    }
                }
            }
        }
    }
    if let Some(q) = &mut p.probe
        && !q.outside
        && q.asked != s.frames.times.len()
    {
        q.asked = s.frames.times.len();
        read_point(s, q.at);
    }

    // Reloj.
    let end = s.frames.times.last().copied().unwrap_or(0.0);
    if s.live && !p.playing {
        // Se queda en lo último que ya se leyó.
        let k = (0..=s.last()).rev().find(|k| s.cache.contains_key(k));
        p.time = k.map_or(0.0, |k| s.frames.times.get(k).copied().unwrap_or(0.0));
    }
    p.time = p.time.clamp(0.0, end);
    p.waiting = false;
    if p.playing {
        let dt = ctx.input(|i| i.stable_dt).min(0.1) as f64;
        let (t, waiting) = advance(
            &s.frames.times,
            |k| s.cache.contains_key(&k),
            p.smooth,
            p.time,
            dt * p.speed,
        );
        p.waiting = waiting;
        p.step = [(t - p.time) as f32, dt as f32];
        p.time = t;
        let k = s.index(t);
        let broken = waiting && (k..=k + 1).any(|k| s.failed.contains(&k));
        if t >= end && !s.live || broken {
            p.playing = false;
        }
        ctx.request_repaint();
    }
    p.jumped = ((p.time - p.before) - p.step[0] as f64).abs() > 1e-3;
    p.before = p.time;
    let at = if s.live && !p.playing {
        s.last()
    } else {
        s.index(p.time)
    };
    s.fetch(at);
    for e in errors {
        app.push_log(Level::Error, e);
    }
}

/// Avanza `dt` sin pasar de lo que se puede dibujar: el instante anterior y,
/// si hay transición, también el siguiente. Devuelve si tuvo que esperar.
fn advance(
    times: &[f64],
    ready: impl Fn(usize) -> bool,
    smooth: bool,
    t: f64,
    dt: f64,
) -> (f64, bool) {
    let last = times.len().saturating_sub(1);
    let drawable = |k: usize| ready(k) && (!smooth || k == last || ready(k + 1));
    let mut k = times.partition_point(|x| *x <= t).saturating_sub(1);
    if times.is_empty() || !drawable(k) {
        return (t, true);
    }
    let goal = (t + dt).min(times[last]);
    while k < last && times[k + 1] <= goal {
        if !drawable(k + 1) {
            // El instante siguiente, exacto, si al menos ese ya está.
            let stop = if ready(k + 1) {
                times[k + 1]
            } else {
                t.max(times[k + 1] - 1e-6)
            };
            return (stop, true);
        }
        k += 1;
    }
    (goal, false)
}

impl Playback {
    /// Siguiendo una corrida en marcha, siempre en su último instante.
    pub(crate) fn is_live(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.live)
    }

    pub(crate) fn scene(&self) -> Option<(u64, &Arc<RunScene>)> {
        let s = self.source.as_ref()?;
        Some((s.id, s.fixed.as_ref()?))
    }

    /// Instantes a dibujar. Si el que corresponde todavía no se leyó, el
    /// anterior más cercano que sí.
    pub(crate) fn view(&self) -> Option<View> {
        let s = self.source.as_ref()?;
        let want = s.index(self.time);
        let k = (0..=want).rev().find(|k| s.cache.contains_key(k))?;
        let get = |k: usize| Some((k, s.cache.get(&k)?.snapshot.clone()));
        let a = get(k)?;
        let (b, blend) = match get(k + 1) {
            Some(b) if self.smooth && k == want => {
                let (t0, t1) = (s.frames.times[k], *s.frames.times.get(k + 1)?);
                (b, ((self.time - t0) / (t1 - t0)) as f32)
            }
            _ => (a.clone(), 0.0),
        };
        Some(View {
            source: s.id,
            a,
            b,
            blend,
            tops: s.tops,
        })
    }

    /// Lluvia en el instante mostrado y la mayor de la tormenta (m/s). `None`
    /// si la corrida no tiene lluvia.
    pub(crate) fn rain(&self) -> Option<[f64; 2]> {
        let h = self.scene()?.1.rain.as_ref()?;
        let peak = h.peak_m_s();
        (peak > 0.0).then(|| [h.intensity_at(self.time), peak])
    }

    pub(crate) fn directory(&self) -> Option<&PathBuf> {
        Some(&self.source.as_ref()?.frames.dir)
    }

    pub(crate) fn frame_time(&self, k: usize) -> Option<f64> {
        self.source.as_ref()?.frames.times.get(k).copied()
    }

    /// Nivel de cada nodo de la red en el instante mostrado, interpolado
    /// entre las filas de la tabla. En el orden de los nodos.
    pub(crate) fn node_levels(&self) -> Option<Vec<f64>> {
        let (_, cols) = self.source.as_ref()?.levels.as_ref()?;
        let t = cols.first()?;
        let k = t.partition_point(|x| *x <= self.time);
        Some(
            cols[1..]
                .iter()
                .map(|c| match (k.checked_sub(1), c.get(k)) {
                    (Some(j), Some(b)) => c[j] + (b - c[j]) * (self.time - t[j]) / (t[k] - t[j]),
                    (Some(j), None) => c[j],
                    (None, Some(b)) => *b,
                    (None, None) => f64::NAN,
                })
                .collect(),
        )
    }

    /// Instantes guardados.
    pub(crate) fn count(&self) -> usize {
        self.source.as_ref().map_or(0, |s| s.frames.times.len())
    }

    /// El instante no se pudo leer.
    pub(crate) fn unreadable(&self, k: usize) -> bool {
        self.source.as_ref().is_some_and(|s| s.failed.contains(&k))
    }

    /// Va al instante guardado número `k`.
    pub(crate) fn go(&mut self, k: usize) {
        if let Some(s) = &self.source {
            self.time = s.frames.times.get(k).copied().unwrap_or(self.time);
            self.playing = false;
        }
    }

    pub(crate) fn ask(&mut self, at: [f64; 2]) {
        self.probe = Some(Probe {
            at,
            series: None,
            asked: 0,
            outside: false,
        });
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Icon {
    Start,
    Previous,
    Play,
    Pause,
    Next,
}

/// Botón con el símbolo dibujado: la fuente no trae los de reproducción.
fn icon(ui: &mut egui::Ui, i: Icon, hint: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(28.0, 20.0), egui::Sense::click());
    let v = ui.style().interact(&r);
    let p = ui.painter();
    p.rect_filled(rect, v.corner_radius, v.weak_bg_fill);
    let c = rect.center();
    let ink = v.fg_stroke.color;
    let bar = |x: f32, w: f32| {
        p.rect_filled(
            egui::Rect::from_center_size(c + egui::vec2(x, 0.0), egui::vec2(w, 10.0)),
            0.0,
            ink,
        );
    };
    // Triángulo con la punta en `x`, hacia ese lado.
    let arrow = |x: f32, w: f32| {
        let pts = [[x, 0.0], [x - w, -5.0], [x - w, 5.0]];
        p.add(egui::Shape::convex_polygon(
            pts.map(|q| c + egui::Vec2::from(q)).to_vec(),
            ink,
            Stroke::NONE,
        ));
    };
    match i {
        Icon::Play => arrow(5.0, 9.0),
        Icon::Pause => {
            bar(-3.0, 3.0);
            bar(3.0, 3.0);
        }
        Icon::Next => {
            arrow(3.0, 7.0);
            bar(4.5, 2.0);
        }
        Icon::Previous => {
            arrow(-3.0, -7.0);
            bar(-4.5, 2.0);
        }
        Icon::Start => {
            arrow(-3.0, -5.0);
            arrow(3.0, -5.0);
            bar(-4.5, 2.0);
        }
    }
    r.on_hover_text(hint).clicked()
}

/// Controles de reproducción, compartidos por los paneles.
pub(crate) fn controls(app: &mut AppState, ui: &mut egui::Ui) {
    let mut play = false;
    let live_available = crate::surface_ui::running(app);
    let p = &mut app.playback;
    if live_available {
        ui.checkbox(&mut p.follow, "Ver la corrida en marcha");
    }
    let Some(s) = &p.source else { return };
    let (live, k, last) = (s.live, s.index(p.time), s.last());
    if live && !p.playing {
        ui.label(format!(
            "En marcha: {} instantes guardados, hasta {:.1} min",
            s.frames.times.len(),
            s.frames.times.last().copied().unwrap_or(0.0) / MIN
        ));
        return;
    }
    let on_frame = s
        .frames
        .times
        .get(k)
        .is_some_and(|t| (p.time - t).abs() < 1e-6);
    let mut go = None;
    if icon(ui, Icon::Start, "Al inicio") {
        go = Some(0);
    }
    if icon(ui, Icon::Previous, "Instante guardado anterior") {
        go = Some(if on_frame { k.saturating_sub(1) } else { k });
    }
    let (i, hint) = if p.playing {
        (Icon::Pause, "Pausar")
    } else {
        (Icon::Play, "Reproducir")
    };
    if icon(ui, i, hint) && last > 0 {
        play = !p.playing;
        p.playing = play;
        if play && p.time >= s.frames.times[last] {
            p.time = 0.0;
        }
    }
    if icon(ui, Icon::Next, "Instante guardado siguiente") {
        go = Some((k + 1).min(last));
    }
    if let Some(k) = go {
        p.go(k);
    }
    let speed = |s: f64| {
        if s < MIN {
            format!("{s:.0} s por segundo")
        } else {
            format!("{:.0} min por segundo", s / MIN)
        }
    };
    egui::ComboBox::from_id_salt("speed")
        .selected_text(speed(p.speed))
        .show_ui(ui, |ui| {
            for s in SPEEDS {
                ui.selectable_value(&mut p.speed, s, speed(s));
            }
        });
    ui.checkbox(&mut p.smooth, "Transición entre instantes")
        .on_hover_text(
            "Interpola linealmente entre dos instantes guardados. Sin tildar se ven sólo los instantes que calculó el modelo.",
        );
    if let Some(s) = &p.source {
        let (t, k) = (&s.frames.times, s.index(p.time));
        ui.label(RichText::new(format!("{:.1} min", p.time / MIN)).strong());
        let shown = t.get(k).copied().unwrap_or(0.0);
        let between = p.smooth && (p.time - shown).abs() > 1e-6 && k < last;
        ui.label(muted(if between {
            format!(
                "interpolado entre {:.1} y {:.1}",
                shown / MIN,
                t[k + 1] / MIN
            )
        } else {
            format!("instante guardado: {:.1} min", shown / MIN)
        }));
        if p.waiting {
            ui.spinner();
        }
        if p.playing {
            let dt = ui.input(|i| i.stable_dt).max(1e-3);
            ui.label(muted(format!("{:.0} cuadros/s", 1.0 / dt)));
        }
    }
    if play {
        crate::surface_ui::show_frames(app);
    }
}

pub(crate) fn panel(app: &mut AppState, ui: &mut egui::Ui) {
    if app.open.is_none() {
        ui.label(muted("Sin proyecto abierto."));
        return;
    }
    if app.playback.source.is_none() {
        ui.label(muted("Sin corridas. Superficie 2D > Simular."));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        controls(app, ui);
        if !app.playback.is_live()
            && let Some(r) = crate::surface_ui::chosen_run(app)
        {
            ui.separator();
            ui.label(muted(crate::surface_ui::run_label(r)));
        }
    });
    let p = &mut app.playback;
    let Some(s) = &p.source else { return };
    let end = s.frames.times.last().copied().unwrap_or(0.0);
    let mut close = false;
    if let Some(q) = &p.probe {
        ui.horizontal(|ui| {
            ui.label(format!("Punto X {:.2}  Y {:.2}", q.at[0], q.at[1]));
            if q.outside {
                ui.colored_label(theme::WARN, "fuera de la malla");
            } else if q.series.as_ref().is_some_and(|v| v[0][0] < 0.0) {
                ui.colored_label(theme::WARN, "celda fuera del dominio o edificio");
            }
            close = ui.button("Quitar").clicked();
        });
    } else {
        ui.label(muted(
            "Clic en la Vista 3D, o clic derecho en la 2D, para ver el tirante en ese punto.",
        ));
    }
    if end > 0.0 {
        let probe = p
            .probe
            .as_ref()
            .and_then(|q| q.series.as_ref())
            .filter(|v| v[0][0] >= 0.0);
        if let Some(t) = track(ui, s, probe, end, p.time) {
            p.time = t;
            p.playing = false;
        }
    }
    if close {
        p.probe = None;
    }
}

/// Lluvia, tirante en el punto e instantes guardados sobre un mismo eje de
/// tiempo. Devuelve el tiempo elegido al arrastrar.
fn track(
    ui: &mut egui::Ui,
    s: &Source,
    probe: Option<&PointSeries>,
    end: f64,
    now: f64,
) -> Option<f64> {
    let size = egui::vec2(
        ui.available_width().max(200.0),
        ui.available_height().clamp(74.0, 240.0),
    );
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let plot = egui::Rect::from_min_max(
        rect.min + egui::vec2(58.0, 4.0),
        rect.max - egui::vec2(14.0, 24.0),
    );
    let font = egui::FontId::proportional(11.0);
    let ink = ui.visuals().text_color();
    let x = |t: f64| plot.left() + (t / end) as f32 * plot.width();
    let write = |at, align, t: String, c| painter.text(at, align, t, font.clone(), c);

    // Lluvia: volumen de cada fila sobre su duración.
    let rain: Vec<(f64, f64, f64)> = s
        .series
        .as_ref()
        .and_then(|(h, c)| {
            let k = h.iter().position(|n| n == "lluvia_m3")?;
            let (t, v) = (&c[0], &c[k]);
            Some(
                (0..t.len())
                    .map(|i| {
                        let (t0, v0) = if i == 0 {
                            (0.0, 0.0)
                        } else {
                            (t[i - 1], v[i - 1])
                        };
                        (t0, t[i], (v[i] - v0) / (t[i] - t0).max(1e-9))
                    })
                    .collect(),
            )
        })
        .unwrap_or_default();
    let has_rain = rain.iter().any(|r| r.2 > 0.0);
    let strips = 1 + usize::from(has_rain && probe.is_some());
    let strip = |i: usize| {
        let h = (plot.height() - 10.0 * (strips - 1) as f32) / strips as f32;
        egui::Rect::from_min_size(
            plot.min + egui::vec2(0.0, i as f32 * (h + 10.0)),
            egui::vec2(plot.width(), h),
        )
    };
    painter.rect_filled(plot, 0.0, ui.visuals().extreme_bg_color);
    let axis = |r: egui::Rect, top: f64, unit: &str| {
        write(
            egui::pos2(r.left() - 5.0, r.top()),
            egui::Align2::RIGHT_TOP,
            format!("{}", (top * 1e4).round() / 1e4),
            theme::MUTED,
        );
        write(
            egui::pos2(r.left() - 5.0, r.top() + 12.0),
            egui::Align2::RIGHT_TOP,
            unit.into(),
            theme::MUTED,
        );
        painter.hline(
            r.x_range(),
            r.bottom(),
            Stroke::new(1.0, Color32::from_gray(70)),
        );
    };
    let ceil = |v: f64| {
        let s = nice_step(v, 2.0);
        (v / s).ceil() * s
    };
    // El rótulo va en una franja propia, arriba de los datos.
    let title = |i: usize, t: String| {
        let r = strip(i);
        write(
            r.left_top() + egui::vec2(6.0, 1.0),
            egui::Align2::LEFT_TOP,
            t,
            ink,
        );
        r.with_min_y(r.top() + 15.0)
    };
    if has_rain {
        let r = title(0, "Lluvia sobre el modelo".into());
        let top = ceil(rain.iter().fold(0.0, |a, r| f64::max(a, r.2)));
        for (t0, t1, q) in &rain {
            let h = (q / top) as f32 * r.height();
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(*t0) + 0.5, r.bottom() - h),
                    egui::pos2((x(*t1) - 0.5).max(x(*t0) + 1.0), r.bottom()),
                ),
                0.0,
                theme::ACCENT.gamma_multiply(0.7),
            );
        }
        axis(r, top, "m³/s");
    }
    if let Some(v) = probe {
        let peak = v.iter().fold(0f32, |a, c| a.max(c[0])) as f64;
        let r = title(
            strips - 1,
            format!("Tirante en el punto: máximo {peak:.3} m"),
        );
        let top = if peak > 0.0 { ceil(peak) } else { 1.0 };
        let pts: Vec<_> = v
            .iter()
            .zip(&s.frames.times)
            .map(|(c, t)| egui::pos2(x(*t), r.bottom() - (c[0] as f64 / top) as f32 * r.height()))
            .collect();
        painter.add(egui::Shape::line(pts, Stroke::new(2.0, theme::ACCENT)));
        axis(r, top, "m");
    }
    // Instantes guardados: más claros los que ya están en memoria.
    for (k, t) in s.frames.times.iter().enumerate() {
        let c = if s.cache.contains_key(&k) { 200 } else { 95 };
        painter.vline(
            x(*t),
            plot.bottom()..=plot.bottom() + 5.0,
            Stroke::new(1.0, Color32::from_gray(c)),
        );
    }
    let step = nice_step(end / MIN, 10.0);
    for k in 0..=(end / MIN / step * (1.0 + 1e-9)) as usize {
        let v = k as f64 * step;
        write(
            egui::pos2(x(v * MIN), plot.bottom() + 7.0),
            egui::Align2::CENTER_TOP,
            format!(
                "{}{}",
                (v * 1e6).round() / 1e6,
                if k == 0 { " min" } else { "" }
            ),
            theme::MUTED,
        );
    }
    let at = x(now);
    painter.vline(at, plot.y_range(), Stroke::new(1.5, Color32::WHITE));
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(at - 5.0, plot.bottom() + 6.0),
            egui::pos2(at + 5.0, plot.bottom() + 6.0),
            egui::pos2(at, plot.bottom() - 2.0),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
    let q = resp.interact_pointer_pos()?;
    let t = ((q.x - plot.left()) / plot.width()) as f64 * end;
    Some(t.clamp(0.0, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_ignores_isolated_peaks_and_dry_cells() {
        let mut cells = vec![[0.5, 0.3, 0.4, 0.0]; 1000];
        cells[0] = [9.0, 8.0, 0.0, 0.0];
        cells.extend([[0.001, 5.0, 0.0, 0.0]; 1000]);
        let s = Snapshot {
            width: 2000,
            height: 1,
            cells,
        };
        assert_eq!(tops(&s), [0.5, 0.5]);
    }

    fn source(times: Vec<f64>) -> Source {
        let (tx, rx) = channel();
        Source {
            frames: Frames {
                dir: PathBuf::new(),
                times,
            },
            live: false,
            id: 1,
            fixed: None,
            tops: [1.0; 2],
            cache: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            tx,
            rx,
            series: None,
            levels: None,
            tables_at: 0,
        }
    }

    fn put(s: &mut Source, k: usize) {
        let snapshot = Arc::new(Snapshot {
            width: 1,
            height: 1,
            cells: vec![[k as f32, 0.0, 0.0, 0.0]],
        });
        s.cache.insert(
            k,
            Loaded {
                snapshot,
                tops: [1.0; 2],
            },
        );
    }

    #[test]
    fn the_clock_waits_for_unread_frames() {
        let t = [0.0, 60.0, 120.0, 150.0];
        let go = |ready: &[usize], smooth, from, dt| {
            advance(&t, |k| ready.contains(&k), smooth, from, dt)
        };
        assert_eq!(go(&[0, 1, 2, 3], true, 10.0, 80.0), (90.0, false));
        assert_eq!(go(&[0, 1, 2, 3], true, 10.0, 1e4), (150.0, false));
        // Con transición hace falta también el que sigue.
        assert_eq!(go(&[0, 1], true, 10.0, 80.0), (60.0, true));
        assert_eq!(go(&[0, 1], true, 60.0, 80.0), (60.0, true));
        assert_eq!(go(&[0, 1], false, 10.0, 80.0), (90.0, false));
        assert_eq!(go(&[0], false, 10.0, 80.0), (60.0 - 1e-6, true));
        assert_eq!(go(&[1], true, 10.0, 80.0), (10.0, true));
        assert_eq!(go(&[], true, 0.0, 1.0), (0.0, true));
    }

    /// Sólo se interpola entre instantes contiguos y leídos.
    #[test]
    fn view_interpolates_only_between_real_neighbours() {
        let mut p = Playback::default();
        let mut s = source(vec![0.0, 60.0, 100.0]);
        put(&mut s, 0);
        put(&mut s, 2);
        p.source = Some(s);
        p.time = 30.0;
        let v = p.view().unwrap();
        assert_eq!((v.a.0, v.b.0, v.blend), (0, 0, 0.0));
        put(p.source.as_mut().unwrap(), 1);
        let v = p.view().unwrap();
        assert_eq!((v.a.0, v.b.0, v.blend), (0, 1, 0.5));
        p.time = 90.0;
        let v = p.view().unwrap();
        assert_eq!((v.a.0, v.b.0, v.blend), (1, 2, 0.75));
        p.smooth = false;
        let v = p.view().unwrap();
        assert_eq!((v.a.0, v.b.0, v.blend), (1, 1, 0.0));
        p.time = 100.0;
        assert_eq!(p.view().unwrap().a.0, 2);
    }

    #[test]
    fn node_levels_follow_the_table() {
        let mut s = source(vec![0.0, 60.0]);
        s.levels = Some((
            vec!["t".into(), "A".into()],
            vec![vec![10.0, 20.0], vec![1.0, 3.0]],
        ));
        let mut p = Playback {
            source: Some(s),
            ..Playback::default()
        };
        for (t, z) in [
            (0.0, 1.0),
            (10.0, 1.0),
            (15.0, 2.0),
            (20.0, 3.0),
            (60.0, 3.0),
        ] {
            p.time = t;
            assert_eq!(p.node_levels().unwrap(), [z], "{t}");
        }
    }
}
