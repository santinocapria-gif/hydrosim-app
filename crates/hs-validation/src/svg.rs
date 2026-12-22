//! Gráficos de líneas en SVG, en paneles con la misma escala de tiempo.

use crate::num;
use crate::series::Series;
use std::fmt::Write;

const PAPER: &str = "#ffffff";
const INK: &str = "#1f2328";
const MUTED: &str = "#656d76";
const GRID: &str = "#e3e6ea";
const BAND: &str = "#d3d8de";
const MODEL: &str = "#1f6feb";
const MEASURED: &str = "#c2410c";

const W: f64 = 420.0;
const H: f64 = 190.0;
const LEFT: f64 = 52.0;
const TOP: f64 = 30.0;
const PLOT_W: f64 = W - LEFT - 14.0;
const PLOT_H: f64 = H - TOP - 26.0;

/// Un panel: la serie propia y, detrás, el rango de los otros motores o la
/// medición.
#[derive(Debug, Clone, Default)]
pub struct Panel {
    pub title: String,
    pub model: Series,
    pub others: Vec<Series>,
    pub measured: Option<Series>,
}

pub struct Chart<'a> {
    pub title: &'a str,
    /// Unidad del eje vertical.
    pub y: &'a str,
    /// Unidad del eje horizontal y segundos por unidad.
    pub x: (&'a str, f64),
    pub panels: Vec<Panel>,
}

/// Pasos "redondos": 1, 2 o 5 por una potencia de diez.
fn ticks(lo: f64, hi: f64, n: f64) -> (Vec<f64>, usize) {
    let raw = (hi - lo) / n;
    let p = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * p)
        .find(|s| *s >= raw * 0.999)
        .unwrap_or(10.0 * p);
    let first = (lo / step - 1e-6).ceil() as i64;
    let last = (hi / step + 1e-6).floor() as i64;
    let decimals = (-step.log10().floor()).max(0.0) as usize;
    let v = (first..=last).map(|k| k as f64 * step).collect();
    (v, decimals)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Tramos continuos de una serie en coordenadas de la figura.
fn path(s: &Series, x: impl Fn(f64) -> f64, y: impl Fn(f64) -> f64) -> String {
    let mut d = String::new();
    let mut pen = false;
    for (t, v) in s.t.iter().zip(&s.v) {
        match v {
            Some(v) => {
                let c = if pen { 'L' } else { 'M' };
                let _ = write!(d, "{c}{:.1} {:.1}", x(*t), y(*v));
                pen = true;
            }
            None => pen = false,
        }
    }
    d
}

/// Rango `[mínimo, máximo]` de los otros motores en cada instante en que al
/// menos dos tienen agua.
fn envelope(others: &[Series]) -> Vec<(f64, f64, f64)> {
    let Some(first) = others.iter().max_by_key(|s| s.t.len()) else {
        return Vec::new();
    };
    first
        .t
        .iter()
        .filter_map(|t| {
            let v: Vec<f64> = others.iter().filter_map(|s| s.at(*t)).collect();
            (v.len() > 1).then(|| {
                let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
                let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                (*t, lo, hi)
            })
        })
        .collect()
}

pub fn render(c: &Chart) -> String {
    let cols = c.panels.len().clamp(1, 2);
    let rows = c.panels.len().div_ceil(cols);
    let head = 62.0;
    let (w, h) = (cols as f64 * W, head + rows as f64 * H);
    let mut o = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" font-family="system-ui, 'Segoe UI', sans-serif" role="img"><title>{0}</title><rect width="{w}" height="{h}" fill="{PAPER}"/><text x="14" y="22" font-size="15" font-weight="600" fill="{INK}">{0}</text>"#,
        escape(c.title)
    );
    let mut x0 = 14.0;
    let mut legend = |mark: String, text: &str, width: f64| {
        let _ = write!(
            o,
            r#"<g transform="translate({x0} 40)">{mark}<text x="28" y="4" font-size="12" fill="{MUTED}">{text}</text></g>"#
        );
        x0 += width;
    };
    let line = |color: &str, width: f64| {
        format!(r#"<path d="M0 0H20" stroke="{color}" stroke-width="{width}" fill="none"/>"#)
    };
    legend(line(MODEL, 2.0), "HYDROSIM", 110.0);
    if c.panels.iter().any(|p| !p.others.is_empty()) {
        legend(line(BAND, 10.0), "Rango de los otros motores", 200.0);
    }
    if c.panels.iter().any(|p| p.measured.is_some()) {
        legend(line(MEASURED, 1.5), "Medido", 90.0);
    }
    for (k, p) in c.panels.iter().enumerate() {
        panel(
            &mut o,
            c,
            p,
            (k % cols) as f64 * W,
            head + (k / cols) as f64 * H,
        );
    }
    o.push_str("</svg>\n");
    o
}

fn panel(o: &mut String, c: &Chart, p: &Panel, ox: f64, oy: f64) {
    let band = envelope(&p.others);
    let values = || {
        p.model
            .v
            .iter()
            .chain(p.measured.iter().flat_map(|m| &m.v))
            .flatten()
            .copied()
            .chain(band.iter().flat_map(|b| [b.1, b.2]))
    };
    let (mut lo, mut hi) = values().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
        (a.min(v), b.max(v))
    });
    let title = escape(&p.title);
    let _ = write!(
        o,
        r#"<g transform="translate({ox} {oy})"><text x="{LEFT}" y="18" font-size="12" font-weight="600" fill="{INK}">{title}</text>"#
    );
    if lo > hi {
        let _ = write!(
            o,
            r#"<text x="{LEFT}" y="{}" font-size="12" fill="{MUTED}">Seco en todos los modelos</text></g>"#,
            TOP + 20.0
        );
        return;
    }
    let pad = ((hi - lo) * 0.08).max(1e-3);
    (lo, hi) = (lo - pad, hi + pad);
    let end = p.model.t.last().copied().unwrap_or(1.0) / c.x.1;
    let x = |t: f64| LEFT + PLOT_W * t / c.x.1 / end;
    let y = |v: f64| TOP + PLOT_H * (hi - v) / (hi - lo);
    let (ty, dy) = ticks(lo, hi, 4.0);
    for v in ty {
        let _ = write!(
            o,
            r#"<path d="M{LEFT} {0:.1}h{PLOT_W}" stroke="{GRID}"/><text x="{1}" y="{2:.1}" font-size="11" text-anchor="end" fill="{MUTED}">{3}</text>"#,
            y(v),
            LEFT - 6.0,
            y(v) + 4.0,
            num(v, dy)
        );
    }
    let (tx, dx) = ticks(0.0, end, 5.0);
    for t in tx {
        let _ = write!(
            o,
            r#"<text x="{:.1}" y="{}" font-size="11" text-anchor="middle" fill="{MUTED}">{}</text>"#,
            LEFT + PLOT_W * t / end,
            TOP + PLOT_H + 16.0,
            num(t, dx)
        );
    }
    let _ = write!(
        o,
        r#"<text x="{}" y="18" font-size="11" text-anchor="end" fill="{MUTED}">{} · {}</text>"#,
        W - 14.0,
        escape(c.y),
        escape(c.x.0)
    );
    if !band.is_empty() {
        let mut d = String::new();
        for (k, b) in band.iter().enumerate() {
            let c = if k == 0 { 'M' } else { 'L' };
            let _ = write!(d, "{c}{:.1} {:.1}", x(b.0), y(b.2));
        }
        for b in band.iter().rev() {
            let _ = write!(d, "L{:.1} {:.1}", x(b.0), y(b.1));
        }
        // El borde evita que desaparezca donde todos coinciden.
        let _ = write!(
            o,
            r#"<path d="{d}Z" fill="{BAND}" stroke="{BAND}" stroke-width="5" stroke-linejoin="round"/>"#
        );
    }
    if let Some(m) = &p.measured {
        let _ = write!(
            o,
            r#"<path d="{}" fill="none" stroke="{MEASURED}" stroke-width="1.5"/>"#,
            path(m, x, y)
        );
    }
    let _ = write!(
        o,
        r#"<path d="{}" fill="none" stroke="{MODEL}" stroke-width="2" stroke-linejoin="round"/></g>"#,
        path(&p.model, x, y)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_are_round_and_inside() {
        assert_eq!(
            ticks(0.0, 5.0, 5.0),
            (vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0], 0)
        );
        let (t, d) = ticks(9.65, 10.38, 4.0);
        assert_eq!(d, 1);
        assert!((t[0] - 9.8).abs() < 1e-9 && t.len() == 3, "{t:?}");
    }

    #[test]
    fn dry_gaps_break_the_line() {
        let s = Series {
            t: vec![0.0, 1.0, 2.0, 3.0],
            v: vec![Some(1.0), None, Some(1.0), Some(2.0)],
        };
        let d = path(&s, |t| t, |v| v);
        assert_eq!(d, "M0.0 1.0M2.0 1.0L3.0 2.0");
    }
}
