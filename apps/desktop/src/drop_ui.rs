//! Recorrido de una gota en la vista 2D: se toca un punto del terreno y una
//! gota baja por la pendiente dejando su línea. Es topográfico, no hidráulico.

use crate::app::{AppState, Level};
use crate::terrain_ui::{MapXform, active_raster};
use eframe::egui::{self, Color32, Pos2, Stroke, Vec2};
use hs_terrain::hydro::{FlowAnalysis, Trail, TrailEnd, analyze};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use uuid::Uuid;

const LINE: Color32 = Color32::from_rgb(30, 110, 255);
/// Duración de la animación: según las celdas recorridas, entre estos límites.
const SECONDS_PER_CELL: f64 = 0.02;
const SECONDS: std::ops::RangeInclusive<f64> = 2.0..=8.0;

/// Análisis del terreno y recorrido (`None` si el punto no tiene dato).
type Found = Result<(Arc<FlowAnalysis>, Option<Trail>), String>;

struct Shown {
    terrain: Uuid,
    trail: Trail,
    /// Distancia recorrida al llegar a cada punto.
    at: Vec<f64>,
    /// Hora del primer cuadro dibujado.
    began: Option<f64>,
}

#[derive(Default)]
pub(crate) struct DropUi {
    /// Último terreno analizado, para no repetirlo en cada toque.
    flow: Option<(Uuid, Arc<FlowAnalysis>)>,
    job: Option<(Uuid, Receiver<Found>)>,
    /// Punto tocado mientras se calculaba el anterior.
    queued: Option<[f64; 2]>,
    shown: Option<Shown>,
    message: Option<String>,
}

impl DropUi {
    pub(crate) fn clear(&mut self) {
        (self.queued, self.shown, self.message) = (None, None, None);
    }

    pub(crate) fn forget_terrain(&mut self, id: Uuid) {
        if self.flow.as_ref().is_some_and(|f| f.0 == id) {
            self.flow = None;
        }
        if self.shown.as_ref().is_some_and(|s| s.terrain == id) {
            self.shown = None;
        }
    }
}

/// Suelta una gota en `p`.
pub(crate) fn release(app: &mut AppState, p: [f64; 2]) {
    app.terrain.drop.clear();
    let Some((id, raster)) = active_raster(app) else {
        app.terrain.drop.message = Some("No hay un terreno activo.".into());
        return;
    };
    if app.terrain.drop.job.is_some() {
        app.terrain.drop.queued = Some(p);
        return;
    }
    let known = (app.terrain.drop.flow.as_ref())
        .filter(|f| f.0 == id)
        .map(|f| f.1.clone())
        .or_else(|| crate::hydro_ui::flow(app, id));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let flow = match known {
            Some(f) => Ok(f),
            None => analyze(&raster).map(Arc::new).map_err(|e| e.to_string()),
        };
        let _ = tx.send(flow.map(|f| {
            let trail = f.trail(&raster, p);
            (f, trail)
        }));
    });
    app.terrain.drop.job = Some((id, rx));
}

fn poll(app: &mut AppState) {
    let d = &mut app.terrain.drop;
    let Some((id, rx)) = &d.job else { return };
    let (id, found) = match rx.try_recv() {
        Ok(f) => (*id, f),
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => (*id, Err("el cálculo se interrumpió".into())),
    };
    d.job = None;
    match found {
        Ok((flow, trail)) => {
            d.flow = Some((id, flow));
            match trail {
                Some(trail) => {
                    let at = distances(&trail.points);
                    d.shown = Some(Shown {
                        terrain: id,
                        trail,
                        at,
                        began: None,
                    });
                }
                None => d.message = Some("Ahí el terreno no tiene dato.".into()),
            }
        }
        Err(e) => {
            d.message = Some(format!("No se pudo trazar: {e}"));
            app.push_log(Level::Error, format!("Recorrido de una gota: {e}"));
        }
    }
    if let Some(p) = app.terrain.drop.queued.take() {
        release(app, p);
    }
}

/// Renglón sobre la vista 2D con el resumen del recorrido.
pub(crate) fn status(app: &mut AppState, ui: &mut egui::Ui) {
    poll(app);
    let active = app.terrain.active;
    let d = &app.terrain.drop;
    let text = if d.job.is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
        "Calculando el recorrido…".into()
    } else if let Some(m) = &d.message {
        m.clone()
    } else if let Some(s) = d.shown.as_ref().filter(|s| active == Some(s.terrain)) {
        summary(&s.trail)
    } else {
        "Recorrido topográfico, no hidráulico.".into()
    };
    ui.label(text);
}

/// Línea y gota sobre la vista 2D.
pub(crate) fn paint(
    app: &mut AppState,
    ctx: &egui::Context,
    painter: &egui::Painter,
    xf: &MapXform,
) {
    let active = app.terrain.active;
    let d = &mut app.terrain.drop;
    let Some(s) = d.shown.as_mut().filter(|s| active == Some(s.terrain)) else {
        return;
    };
    let now = ctx.input(|i| i.time);
    let elapsed = now - *s.began.get_or_insert(now);
    let total = (s.at.len() as f64 * SECONDS_PER_CELL).clamp(*SECONDS.start(), *SECONDS.end());
    let part = (elapsed / total).min(1.0);
    let (n, head) = advance(&s.trail.points, &s.at, part * s.trail.length_m);

    let mut line: Vec<Pos2> = Vec::new();
    let tip = xf.to_screen(head);
    for q in s.trail.points[..n].iter().map(|p| xf.to_screen(*p)) {
        if line.last().is_none_or(|l| l.distance(q) >= 1.0) {
            line.push(q);
        }
    }
    line.push(tip);
    painter.circle(line[0], 4.0, Color32::WHITE, Stroke::new(2.0, LINE));
    painter.line(
        line.clone(),
        Stroke::new(5.0, Color32::from_white_alpha(170)),
    );
    painter.line(line, Stroke::new(3.0, LINE));
    droplet(painter, tip);
    if part < 1.0 {
        ctx.request_repaint();
    }
}

/// Distancia acumulada en cada punto.
fn distances(points: &[[f64; 2]]) -> Vec<f64> {
    let mut sum = 0.0;
    let mut at = vec![0.0];
    for s in points.windows(2) {
        sum += (s[1][0] - s[0][0]).hypot(s[1][1] - s[0][1]);
        at.push(sum);
    }
    at
}

/// Puntos ya pasados y posición de la gota tras recorrer `d`.
fn advance(points: &[[f64; 2]], at: &[f64], d: f64) -> (usize, [f64; 2]) {
    let n = at.partition_point(|x| *x <= d).max(1);
    let a = points[n - 1];
    let Some(b) = points.get(n) else {
        return (n, a);
    };
    let t = (d - at[n - 1]) / (at[n] - at[n - 1]);
    (n, [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])])
}

fn summary(t: &Trail) -> String {
    let end = match t.end {
        TrailEnd::Lowest => format!("llega al punto más bajo del terreno, cota {:.2} m", t.end_m),
        TrailEnd::Edge => format!(
            "sale por el borde del terreno en cota {:.2} m (la más baja es {:.2} m)",
            t.end_m, t.lowest_m
        ),
        TrailEnd::NoData => format!(
            "termina en un hueco sin dato, cota {:.2} m (la más baja es {:.2} m)",
            t.end_m, t.lowest_m
        ),
    };
    format!(
        "Recorre {:.1} m y baja {:.2} m: {end}. Recorrido topográfico, no hidráulico.",
        t.length_m,
        t.start_m - t.end_m
    )
}

/// Gota con la punta hacia arriba; `tip` queda en su centro.
fn droplet(painter: &egui::Painter, tip: Pos2) {
    const R: f32 = 7.0;
    let mut shape = vec![tip + Vec2::new(0.0, -2.2 * R)];
    // Arco entre las dos tangentes que salen de la punta.
    let half = (1.0f32 / 2.2).acos();
    let turn = std::f32::consts::TAU - 2.0 * half;
    for k in 0..=20 {
        let a = -std::f32::consts::FRAC_PI_2 + half + turn * k as f32 / 20.0;
        shape.push(tip + R * Vec2::angled(a));
    }
    let edge = Stroke::new(1.5, Color32::WHITE);
    painter.add(egui::Shape::convex_polygon(shape, LINE, edge));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_advances_by_distance() {
        let p = [[0.0, 0.0], [3.0, 4.0], [3.0, 14.0]];
        let at = distances(&p);
        assert_eq!(at, [0.0, 5.0, 15.0]);
        assert_eq!(advance(&p, &at, 0.0), (1, [0.0, 0.0]));
        assert_eq!(advance(&p, &at, 10.0), (2, [3.0, 9.0]));
        assert_eq!(advance(&p, &at, 15.0), (3, [3.0, 14.0]));
        // Un solo punto: la gota cayó en la salida.
        assert_eq!(advance(&p[..1], &at[..1], 0.0), (1, [0.0, 0.0]));
    }
}
