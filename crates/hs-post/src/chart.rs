//! Gráficos en SVG para informes: curvas, hietogramas y perfiles.

use crate::line::Profile;
use crate::num;
use std::fmt::Write;

pub const INK: &str = "#1f2328";
pub const MUTED: &str = "#656d76";
pub const GRID: &str = "#e3e6ea";
/// Colores por serie, en orden fijo. Las tres primeras se distinguen con
/// daltonismo.
pub const SERIES: [&str; 6] = [
    "#257de0", "#f47230", "#00b894", "#f2a600", "#ee7fac", "#008a17",
];
const GROUND: &str = "#8a7a66";
const WATER: &str = "#9dc8f7";

/// Pasos "redondos": 1, 2 o 5 por una potencia de diez. Devuelve los valores
/// dentro del rango y los decimales para escribirlos.
pub fn ticks(lo: f64, hi: f64, n: f64) -> (Vec<f64>, usize) {
    let raw = (hi - lo) / n;
    let p = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * p)
        .find(|s| *s >= raw * 0.999)
        .unwrap_or(10.0 * p);
    let first = (lo / step - 1e-6).ceil() as i64;
    let last = (hi / step + 1e-6).floor() as i64;
    let decimals = (-(step * 1.0001).log10().floor()).max(0.0) as usize;
    let v = (first..=last).map(|k| k as f64 * step).collect();
    (v, decimals)
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[derive(Debug, Clone, Default)]
pub struct Line {
    pub name: String,
    /// `None` corta la línea.
    pub points: Vec<(f64, Option<f64>)>,
}

/// Marco común: ejes, grilla y conversión a píxeles.
struct Frame {
    out: String,
    left: f64,
    top: f64,
    w: f64,
    h: f64,
    x: [f64; 2],
    y: [f64; 2],
}

const WIDTH: f64 = 640.0;
const HEIGHT: f64 = 260.0;

impl Frame {
    /// `y[0]` es el valor de abajo; puede ser mayor que `y[1]`.
    fn new(labels: [&str; 2], x: [f64; 2], y: [f64; 2], height: f64) -> Self {
        let (left, top) = (64.0, 26.0);
        let mut f = Self {
            out: format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" height="{height}" font-family="'Libertinus Serif',sans-serif"><rect width="{WIDTH}" height="{height}" fill="#ffffff"/>"##
            ),
            left,
            top,
            w: WIDTH - left - 16.0,
            h: height - top - 42.0,
            x,
            y,
        };
        let (lo, hi) = (y[0].min(y[1]), y[0].max(y[1]));
        let (ty, dy) = ticks(lo, hi, 5.0);
        for v in ty {
            let at = f.py(v);
            let _ = write!(
                f.out,
                r#"<path d="M{left} {at:.1}h{}" stroke="{GRID}"/>"#,
                f.w
            );
            f.text(left - 7.0, at + 4.0, "end", MUTED, &num(v, dy));
        }
        let (tx, dx) = ticks(x[0], x[1], 7.0);
        for v in tx {
            f.text(f.px(v), top + f.h + 17.0, "middle", MUTED, &num(v, dx));
        }
        f.text(left, 14.0, "start", INK, labels[1]);
        f.text(left + 0.5 * f.w, height - 7.0, "middle", INK, labels[0]);
        f
    }

    fn px(&self, v: f64) -> f64 {
        self.left + self.w * (v - self.x[0]) / (self.x[1] - self.x[0])
    }

    fn py(&self, v: f64) -> f64 {
        self.top + self.h * (self.y[1] - v) / (self.y[1] - self.y[0])
    }

    fn text(&mut self, x: f64, y: f64, anchor: &str, color: &str, s: &str) {
        let _ = write!(
            self.out,
            r#"<text x="{x:.1}" y="{y:.1}" font-size="12" text-anchor="{anchor}" fill="{color}">{}</text>"#,
            escape(s)
        );
    }

    fn line(&mut self, points: &[(f64, Option<f64>)], color: &str, dash: &str) {
        let mut d = String::new();
        let mut pen = false;
        for (x, y) in points {
            match y.filter(|y| y.is_finite()) {
                Some(y) => {
                    let c = if pen { 'L' } else { 'M' };
                    let _ = write!(d, "{c}{:.1} {:.1}", self.px(*x), self.py(y));
                    pen = true;
                }
                None => pen = false,
            }
        }
        let _ = write!(
            self.out,
            r#"<path d="{d}" fill="none" stroke="{color}" stroke-width="2" stroke-linejoin="round"{dash}/>"#
        );
    }

    /// Referencias en una fila, alineadas a la derecha, arriba del gráfico.
    fn legend(&mut self, items: &[(&str, &str)]) {
        let mut x = self.left + self.w;
        for (name, color) in items.iter().rev() {
            // Ancho aproximado: alcanza para no encimar.
            x -= 7.0 * name.chars().count() as f64;
            self.text(x, 14.0, "start", MUTED, name);
            x -= 22.0;
            let _ = write!(
                self.out,
                r#"<path d="M{x:.1} 10h16" stroke="{color}" stroke-width="3"/>"#
            );
            x -= 14.0;
        }
    }

    fn finish(mut self) -> String {
        self.out.push_str("</svg>");
        self.out
    }
}

/// Rango con margen; nunca vacío.
fn range(v: impl Iterator<Item = f64>, zero: bool) -> [f64; 2] {
    let (mut lo, mut hi) = v
        .filter(|v| v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(v), b.max(v))
        });
    if lo > hi {
        (lo, hi) = (0.0, 1.0);
    }
    if zero {
        (lo, hi) = (lo.min(0.0), hi.max(0.0));
    }
    let pad = if hi - lo > 1e-9 {
        0.06 * (hi - lo)
    } else {
        0.5
    };
    let low = if zero && lo == 0.0 { 0.0 } else { lo - pad };
    let high = if zero && hi == 0.0 && lo < 0.0 {
        0.0
    } else {
        hi + pad
    };
    [low, high]
}

/// Curvas en función del tiempo o de lo que indique `x`. Con más de una serie
/// lleva referencias. `zero`: la escala incluye el cero.
pub fn lines(x: &str, y: &str, lines: &[Line], zero: bool) -> String {
    let xs = || lines.iter().flat_map(|l| l.points.iter().map(|p| p.0));
    let x0 = xs().fold(f64::INFINITY, f64::min);
    let x1 = xs().fold(f64::NEG_INFINITY, f64::max);
    let xr = if x1 > x0 { [x0, x1] } else { [0.0, 1.0] };
    let ys = lines
        .iter()
        .flat_map(|l| l.points.iter().filter_map(|p| p.1));
    let mut f = Frame::new([x, y], xr, range(ys, zero), HEIGHT);
    for (l, c) in lines.iter().zip(SERIES.iter().cycle()) {
        f.line(&l.points, c, "");
    }
    if lines.len() > 1 {
        let items: Vec<_> = lines
            .iter()
            .zip(SERIES.iter().cycle())
            .map(|(l, c)| (l.name.as_str(), *c))
            .collect();
        f.legend(&items);
    }
    f.finish()
}

/// Barras entre bordes consecutivos de `edges`.
pub fn bars(x: &str, y: &str, edges: &[f64], values: &[f64]) -> String {
    let top = values.iter().copied().fold(0.0, f64::max).max(1e-9);
    let end = edges.last().copied().unwrap_or(1.0).max(1e-9);
    let mut f = Frame::new([x, y], [0.0, end], [0.0, 1.06 * top], 200.0);
    let base = f.top + f.h;
    for (e, v) in edges.windows(2).zip(values) {
        let (a, b) = (f.px(e[0]), f.px(e[1]));
        // Separación de un píxel si la barra lo permite.
        let gap = if b - a > 4.0 { 0.5 } else { 0.0 };
        let _ = write!(
            f.out,
            r#"<rect x="{:.2}" y="{:.1}" width="{:.2}" height="{:.1}" fill="{}"/>"#,
            a + gap,
            f.py(*v),
            b - a - 2.0 * gap,
            base - f.py(*v),
            SERIES[0]
        );
    }
    f.finish()
}

/// Corte del terreno con el agua. Escalonado: cada celda tiene un solo valor.
pub fn section(p: &Profile, min: f64) -> String {
    let n = p.pieces.len();
    let levels = (0..n).filter_map(|k| p.level(k, min));
    let y = range(p.bed.iter().copied().chain(levels), false);
    let mut f = Frame::new(
        ["Progresiva (m)", "Cota (m)"],
        [0.0, p.length().max(1e-9)],
        y,
        HEIGHT,
    );
    let base = f.top + f.h;
    let step = |top: &dyn Fn(usize) -> Option<f64>, bottom: &dyn Fn(usize) -> f64, f: &Frame| {
        let mut d = String::new();
        for (k, q) in p.pieces.iter().enumerate() {
            let Some(t) = top(k) else { continue };
            let (a, b) = (f.px(q.from), f.px(q.to));
            let _ = write!(d, "M{a:.2} {:.2}H{b:.2}V{:.2}H{a:.2}Z", f.py(t), bottom(k));
        }
        d
    };
    let water = step(&|k| p.level(k, min), &|k| f.py(p.bed[k]), &f);
    let ground = step(&|k| Some(p.bed[k]).filter(|z| !z.is_nan()), &|_| base, &f);
    let _ = write!(
        f.out,
        r#"<path d="{water}" fill="{WATER}" stroke="{WATER}" stroke-width="0.4"/><path d="{ground}" fill="{GROUND}" stroke="{GROUND}" stroke-width="0.4"/>"#
    );
    f.legend(&[("Agua", WATER), ("Terreno", GROUND)]);
    f.finish()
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
        // 0,001 es una potencia exacta: tres decimales, no cuatro.
        assert_eq!(ticks(0.0, 0.005, 5.0).1, 3);
    }

    #[test]
    fn dry_gaps_break_the_line() {
        let l = Line {
            name: "a".into(),
            points: vec![
                (0.0, Some(1.0)),
                (1.0, None),
                (2.0, Some(1.0)),
                (3.0, Some(2.0)),
            ],
        };
        let s = lines("t", "v", &[l], true);
        let d = s.split("<path d=\"").last().unwrap();
        assert_eq!(d.matches('M').count(), 2, "{d}");
        assert_eq!(d.matches('L').count(), 1);
    }

    #[test]
    fn names_are_escaped_and_empty_data_draws() {
        let l = |n: &str| Line {
            name: n.into(),
            points: vec![],
        };
        let s = lines("t", "v", &[l("a<b"), l("c")], true);
        assert!(s.contains("a&lt;b") && !s.contains("NaN"));
        assert!(!bars("t", "v", &[], &[]).contains("NaN"));
    }
}
