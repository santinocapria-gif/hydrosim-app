//! Mapas por clases en SVG, con sombreado del terreno, edificios, escala y
//! referencias.

use crate::chart::{INK, MUTED, escape, ticks};
use crate::hazard::Hazard;
use crate::num;
use base64::Engine as _;
use hs_core::{HsError, HsResult};
use hs_gis::{Raster, hillshade};
use hs_model::network::Network;
use hs_model::vector::Geometry;
use hs_simulation::RunScene;
use std::fmt::Write;

/// Clase de un mapa y el área que ocupa (m²).
#[derive(Debug, Clone, PartialEq)]
pub struct Class {
    pub label: String,
    pub color: [u8; 3],
    pub area: f64,
}

/// Clases consecutivas: `limits[k]` separa la `k` de la `k + 1`.
#[derive(Debug, Clone)]
pub struct Scale {
    pub labels: Vec<String>,
    pub colors: Vec<[u8; 3]>,
    pub limits: Vec<f64>,
}

impl Scale {
    fn steps(unit: &str, first: Option<f64>, limits: &[f64], colors: &[[u8; 3]]) -> Self {
        // Los decimales que hagan falta, hasta tres.
        let n = |v: f64| {
            let d = (0..3)
                .find(|d| {
                    let v = v * 10f64.powi(*d);
                    (v - v.round()).abs() < 1e-9
                })
                .unwrap_or(3);
            num(v, d as usize)
        };
        let mut labels = vec![match first {
            Some(f) => format!("{} a {} {unit}", n(f), n(limits[0])),
            None => format!("menos de {} {unit}", n(limits[0])),
        }];
        labels.extend(
            limits
                .windows(2)
                .map(|w| format!("{} a {} {unit}", n(w[0]), n(w[1]))),
        );
        labels.push(format!("más de {} {unit}", n(limits[limits.len() - 1])));
        Self {
            labels,
            colors: colors.to_vec(),
            limits: limits.to_vec(),
        }
    }

    /// Tirantes desde `min` (m), que tiene que ser menor que 0,10.
    pub fn depth(min: f64) -> Self {
        Self::steps("m", Some(min), &[0.1, 0.3, 0.5, 1.0, 2.0], &BLUES)
    }

    pub fn speed() -> Self {
        Self::steps("m/s", None, &[0.25, 0.5, 1.0, 2.0, 4.0], &BLUES)
    }

    /// Diferencia de tirante, con el gris para lo que no cambia.
    pub fn difference() -> Self {
        let mut s = Self::steps("m", None, &[-0.3, -0.1, -0.01, 0.01, 0.1, 0.3], &DIVERGING);
        s.labels = [
            "baja más de 0,30 m",
            "baja 0,10 a 0,30 m",
            "baja 0,01 a 0,10 m",
            "sin cambio (± 0,01 m)",
            "sube 0,01 a 0,10 m",
            "sube 0,10 a 0,30 m",
            "sube más de 0,30 m",
        ]
        .map(String::from)
        .to_vec();
        s
    }

    pub fn hazard() -> Self {
        Self {
            labels: Hazard::ALL
                .iter()
                .map(|h| format!("{}: {}", h.label(), h.meaning()))
                .collect(),
            colors: REDS.to_vec(),
            // Para clasificar el número de orden de la clase.
            limits: (0..5).map(|k| k as f64 + 0.5).collect(),
        }
    }

    pub fn class(&self, v: f64) -> u8 {
        self.limits.iter().take_while(|l| v > **l).count() as u8
    }
}

/// Un solo tono, de claro a oscuro.
const BLUES: [[u8; 3]; 6] = [
    [176, 212, 250],
    [122, 180, 244],
    [66, 145, 236],
    [35, 112, 205],
    [23, 80, 158],
    [12, 48, 104],
];
const REDS: [[u8; 3]; 6] = [
    [254, 224, 190],
    [253, 190, 133],
    [246, 145, 80],
    [226, 95, 45],
    [178, 50, 24],
    [105, 20, 14],
];
const DIVERGING: [[u8; 3]; 7] = [
    [23, 80, 158],
    [66, 145, 236],
    [176, 212, 250],
    [205, 208, 212],
    [253, 205, 160],
    [240, 125, 60],
    [178, 50, 24],
];

/// Línea para dibujar encima, con su nombre.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub name: String,
    pub points: Vec<[f64; 2]>,
}

/// Lo que se dibuja sobre las clases.
#[derive(Default, Clone, Copy)]
pub struct Overlay<'a> {
    pub sections: &'a [Section],
    pub network: Option<&'a Network>,
}

pub struct Map {
    pub svg: String,
    pub classes: Vec<Class>,
    /// Tamaño de `svg`.
    size: [f64; 2],
}

impl Map {
    /// El mapa con título arriba y las referencias abajo, para usarlo suelto.
    /// Siempre del mismo tamaño para la misma corrida y escala.
    pub fn sheet(&self, title: &str) -> String {
        let (top, row, columns) = (34.0, 20.0, 3);
        let [w, h] = self.size;
        let rows = self.classes.len().div_ceil(columns);
        let height = top + h + 10.0 + row * rows as f64;
        let mut s = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {height:.1}" width="{w}" height="{height:.1}" font-family="'Libertinus Serif',sans-serif"><rect width="{w}" height="{height:.1}" fill="#ffffff"/><text x="8" y="22" font-size="16" font-weight="bold" fill="{INK}">{}</text><g transform="translate(0 {top})">{}</g>"##,
            escape(title),
            self.svg
        );
        for (k, c) in self.classes.iter().enumerate() {
            let x = 8.0 + (k / rows) as f64 * (w - 8.0) / columns as f64;
            let y = top + h + 6.0 + row * (k % rows) as f64;
            let [r, g, b] = c.color;
            // La primera parte alcanza cuando la clase trae explicación.
            let label = c.label.split(':').next().unwrap_or_default();
            let _ = write!(
                s,
                r##"<rect x="{x:.1}" y="{y:.1}" width="18" height="12" fill="#{r:02x}{g:02x}{b:02x}"/><text x="{:.1}" y="{:.1}" font-size="13" fill="{INK}">{}</text>"##,
                x + 24.0,
                y + 11.0,
                escape(label)
            );
        }
        s.push_str("</svg>");
        s
    }
}

const WIDTH: f64 = 640.0;
const TALLEST: f64 = 560.0;
/// Píxeles de imagen por lado, como mucho.
const PIXELS: usize = 1600;

/// Dibuja `class` (una clase por celda) sobre el terreno de la corrida. Si hay
/// más celdas que píxeles, cada píxel muestra la clase más alta que contiene.
pub fn draw(scene: &RunScene, class: &[Option<u8>], scale: &Scale, over: Overlay) -> HsResult<Map> {
    let bed = &scene.bed;
    if class.len() != bed.data.len() {
        return Err(HsError::InvalidInput(
            "el mapa y el terreno no tienen el mismo tamaño".into(),
        ));
    }
    let area = bed.cell_size().powi(2);
    let mut classes: Vec<Class> = scale
        .labels
        .iter()
        .zip(&scale.colors)
        .map(|(l, c)| Class {
            label: l.clone(),
            color: *c,
            area: 0.0,
        })
        .collect();
    for c in class.iter().flatten() {
        classes[*c as usize].area += area;
    }

    // Recorte: el dominio y una celda alrededor.
    let (mut c0, mut c1, mut r0, mut r1) = (bed.width, 0, bed.height, 0);
    for (k, _) in bed.data.iter().enumerate().filter(|(_, z)| !z.is_nan()) {
        let (c, r) = (k % bed.width, k / bed.width);
        (c0, c1) = (c0.min(c), c1.max(c + 1));
        (r0, r1) = (r0.min(r), r1.max(r + 1));
    }
    if c0 >= c1 {
        return Err(HsError::InvalidInput("la corrida no tiene celdas".into()));
    }
    let (nx, ny) = (c1 - c0, r1 - r0);
    let step = nx.max(ny).div_ceil(PIXELS);
    let (pw, ph) = (nx.div_ceil(step), ny.div_ceil(step));
    let mut rgba = Vec::with_capacity(4 * pw * ph);
    for j in 0..ph {
        for i in 0..pw {
            rgba.extend(pixel(
                bed,
                class,
                scale,
                [c0 + i * step, r0 + j * step],
                [c1, r1],
                step,
            ));
        }
    }

    let cell = bed.cell_size();
    let (w, h) = ((pw * step) as f64 * cell, (ph * step) as f64 * cell);
    let k = (WIDTH / w).min(TALLEST / h);
    let (iw, ih) = (w * k, h * k);
    let left = 0.5 * (WIDTH - iw);
    let height = ih + 34.0;
    let origin = (bed.geo.x0 + c0 as f64 * cell, bed.geo.y0 - r0 as f64 * cell);
    let at = |p: [f64; 2]| (left + k * (p[0] - origin.0), k * (origin.1 - p[1]));

    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 {WIDTH} {height:.1}" width="{WIDTH}" height="{height:.1}" font-family="'Libertinus Serif',sans-serif"><clipPath id="m"><rect x="{left:.1}" y="0" width="{iw:.1}" height="{ih:.1}"/></clipPath><g clip-path="url(#m)"><image x="{left:.2}" y="0" width="{iw:.2}" height="{ih:.2}" preserveAspectRatio="none" style="image-rendering:pixelated" xlink:href="data:image/png;base64,{}"/>"##,
        base64::engine::general_purpose::STANDARD.encode(png(&rgba, pw, ph)?)
    );
    let mut d = String::new();
    for b in &scene.buildings {
        let Geometry::Polygon { exterior, holes } = b else {
            continue;
        };
        for ring in std::iter::once(exterior).chain(holes) {
            for (n, v) in ring.iter().enumerate() {
                let (x, y) = at([v[0], v[1]]);
                let _ = write!(d, "{}{x:.1} {y:.1}", if n == 0 { 'M' } else { 'L' });
            }
            d.push('Z');
        }
    }
    let _ = write!(
        s,
        r##"<path d="{d}" fill="#6e7681" fill-rule="evenodd" stroke="#3d444d" stroke-width="0.4"/>"##
    );
    if let Some(n) = over.network {
        draw_network(&mut s, n, &at);
    }
    for l in over.sections {
        let mut d = String::new();
        for (n, p) in l.points.iter().enumerate() {
            let (x, y) = at(*p);
            let _ = write!(d, "{}{x:.1} {y:.1}", if n == 0 { 'M' } else { 'L' });
        }
        // Blanco debajo: se ve sobre cualquier clase.
        for (c, w) in [("#ffffff", 4.0), (INK, 1.6)] {
            let _ = write!(
                s,
                r#"<path d="{d}" fill="none" stroke="{c}" stroke-width="{w}"/>"#
            );
        }
        if let Some(p) = l.points.first() {
            let (x, y) = at(*p);
            // Hacia el lado con más lugar.
            let (x, anchor) = if x > left + 0.5 * iw {
                (x - 5.0, "end")
            } else {
                (x + 5.0, "start")
            };
            let y = y.clamp(14.0, ih - 5.0);
            let _ = write!(
                s,
                r##"<text x="{x:.1}" y="{y:.1}" text-anchor="{anchor}" font-size="13" font-weight="bold" fill="{INK}" stroke="#ffffff" stroke-width="3" paint-order="stroke">{}</text>"##,
                escape(&l.name)
            );
        }
    }
    s.push_str("</g>");

    // Escala gráfica: el paso redondo cerca de un cuarto del ancho.
    let (t, decimals) = ticks(0.0, w, 4.0);
    let bar = t.get(1).copied().unwrap_or(w);
    let y = ih + 14.0;
    let _ = write!(
        s,
        r#"<path d="M{left:.1} {:.1}v6h{:.1}v-6" fill="none" stroke="{INK}"/><text x="{:.1}" y="{:.1}" font-size="12" fill="{MUTED}">{} m</text><text x="{:.1}" y="{:.1}" font-size="12" text-anchor="end" fill="{MUTED}">Norte hacia arriba</text></svg>"#,
        y - 3.0,
        bar * k,
        left + bar * k + 8.0,
        y + 5.0,
        num(bar, decimals),
        left + iw,
        y + 5.0,
    );
    Ok(Map {
        svg: s,
        classes,
        size: [WIDTH, height],
    })
}

/// Color de un bloque de `step` × `step` celdas.
fn pixel(
    bed: &Raster,
    class: &[Option<u8>],
    scale: &Scale,
    [c, r]: [usize; 2],
    [c1, r1]: [usize; 2],
    step: usize,
) -> [u8; 4] {
    let mut top = None;
    let mut any = None;
    for y in r..(r + step).min(r1) {
        for x in c..(c + step).min(c1) {
            let k = y * bed.width + x;
            top = top.max(class[k]);
            if !bed.data[k].is_nan() {
                any = any.or(Some([x, y]));
            }
        }
    }
    if let Some(k) = top {
        let [r, g, b] = scale.colors[k as usize];
        return [r, g, b, 255];
    }
    let Some([x, y]) = any else { return [0; 4] };
    let z = |dx: isize, dy: isize| {
        let (x, y) = (x as isize + dx, y as isize + dy);
        if x < 0 || y < 0 {
            f32::NAN
        } else {
            bed.get(x as usize, y as usize).unwrap_or(f32::NAN)
        }
    };
    let around = [
        [z(-1, -1), z(0, -1), z(1, -1)],
        [z(-1, 0), z(0, 0), z(1, 0)],
        [z(-1, 1), z(0, 1), z(1, 1)],
    ];
    // Claro, para que no compita con el agua.
    let v = (190.0 + 60.0 * hillshade(around, bed.cell_size(), 1.0)) as u8;
    [v, v, v, 255]
}

fn draw_network(s: &mut String, n: &Network, at: &dyn Fn([f64; 2]) -> (f64, f64)) {
    let mut d = String::new();
    for l in &n.links {
        let (Some(a), Some(b)) = (n.node(l.from), n.node(l.to)) else {
            continue;
        };
        let (a, b) = (at(a.position), at(b.position));
        let _ = write!(d, "M{:.1} {:.1}L{:.1} {:.1}", a.0, a.1, b.0, b.1);
    }
    let _ = write!(
        s,
        r#"<path d="{d}" fill="none" stroke="{INK}" stroke-width="1.2"/>"#
    );
    for k in &n.nodes {
        let (x, y) = at(k.position);
        let _ = write!(
            s,
            r##"<circle cx="{x:.1}" cy="{y:.1}" r="2.6" fill="#ffffff" stroke="{INK}"/>"##
        );
    }
}

/// Guarda una imagen RGBA.
pub fn save_png(path: &std::path::Path, rgba: &[u8], [w, h]: [u32; 2]) -> HsResult<()> {
    Ok(std::fs::write(path, png(rgba, w as usize, h as usize)?)?)
}

fn png(rgba: &[u8], w: usize, h: usize) -> HsResult<Vec<u8>> {
    let mut out = Vec::new();
    let bad = |e: png::EncodingError| HsError::Engine(format!("PNG: {e}"));
    let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
    e.set_color(png::ColorType::Rgba);
    let mut e = e.write_header().map_err(bad)?;
    e.write_image_data(rgba).map_err(bad)?;
    e.finish().map_err(bad)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_gis::GeoTransform;

    #[test]
    fn scales_put_limits_in_the_lower_class() {
        let s = Scale::depth(0.05);
        assert_eq!(s.labels[0], "0,05 a 0,1 m");
        assert_eq!(s.labels[5], "más de 2 m");
        assert_eq!(Scale::depth(0.029).labels[0], "0,029 a 0,1 m");
        assert_eq!((s.class(0.05), s.class(0.1), s.class(0.11)), (0, 0, 1));
        assert_eq!(s.class(9.0), 5);
        let d = Scale::difference();
        assert_eq!(d.labels.len(), d.colors.len());
        assert_eq!((d.class(-1.0), d.class(0.0), d.class(0.5)), (0, 3, 6));
        assert_eq!(d.class(0.05), 4);
    }

    #[test]
    fn a_map_reports_areas_and_keeps_thin_water_when_reduced() {
        let n = 2 * PIXELS;
        let mut bed = vec![1.0; 2 * n];
        bed[0] = f32::NAN;
        let g = GeoTransform::north_up(0.0, 20.0, 10.0);
        let scene = RunScene {
            bed: Raster::new(n, 2, g, None, bed).unwrap(),
            buildings: vec![],
            network: None,
            rain: None,
        };
        let mut class = vec![None; 2 * n];
        class[n + 5] = Some(4);
        let scale = Scale::depth(0.01);
        let m = draw(&scene, &class, &scale, Overlay::default()).unwrap();
        assert_eq!(m.classes[4].area, 100.0);
        assert_eq!(m.classes.iter().map(|c| c.area).sum::<f64>(), 100.0);
        let [r, g, b] = scale.colors[4];
        let got = pixel(&scene.bed, &class, &scale, [4, 0], [n, 2], 2);
        assert_eq!(got, [r, g, b, 255]);
        assert!(m.svg.contains("data:image/png;base64,"));
    }
}
