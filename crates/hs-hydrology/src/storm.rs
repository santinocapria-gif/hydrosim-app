//! Curvas IDF y construcción de hietogramas.

use hs_core::{HsError, HsResult};
use hs_model::hydrology::{Hyetograph, MM, MM_H};

fn bad<T>(m: impl Into<String>) -> HsResult<T> {
    Err(HsError::InvalidInput(m.into()))
}

/// Curva intensidad–duración–frecuencia. No se incluyen curvas de ninguna
/// localidad: los parámetros los aporta el usuario con su fuente.
#[derive(Debug, Clone, PartialEq)]
pub enum Idf {
    /// `i[mm/h] = a·T^m / (d[min] + c)^n`, T en años.
    Formula { a: f64, m: f64, c: f64, n: f64 },
    /// Pares (duración min, intensidad mm/h) para una recurrencia dada;
    /// interpolación log-log, sin extrapolar.
    Table(Vec<(f64, f64)>),
}

impl Idf {
    /// Intensidad media (mm/h) para duración `d_min` y recurrencia `t_years`
    /// (ignorada en tablas).
    pub fn intensity(&self, d_min: f64, t_years: f64) -> HsResult<f64> {
        if !(d_min.is_finite() && d_min > 0.0) {
            return bad("duración inválida");
        }
        match self {
            Idf::Formula { a, m, c, n } => {
                if !(t_years.is_finite() && t_years > 0.0) {
                    return bad("recurrencia inválida");
                }
                let i = a * t_years.powf(*m) / (d_min + c).powf(*n);
                if i.is_finite() && i > 0.0 {
                    Ok(i)
                } else {
                    bad("la fórmula IDF no da una intensidad válida")
                }
            }
            Idf::Table(v) => {
                check_table(v)?;
                let (lo, hi) = (v[0].0, v[v.len() - 1].0);
                if d_min < lo || d_min > hi {
                    return bad(format!(
                        "duración {d_min} min fuera de la tabla ({lo}–{hi} min); no se extrapola"
                    ));
                }
                let k = v.partition_point(|p| p.0 < d_min).clamp(1, v.len() - 1);
                let (a, b) = (v[k - 1], v[k]);
                let w = (d_min / a.0).ln() / (b.0 / a.0).ln();
                Ok((a.1.ln() * (1.0 - w) + b.1.ln() * w).exp())
            }
        }
    }
}

fn check_table(v: &[(f64, f64)]) -> HsResult<()> {
    if v.len() < 2
        || v.windows(2).any(|w| w[1].0 <= w[0].0)
        || v.iter().any(|p| !(p.0 > 0.0 && p.1 > 0.0))
    {
        return bad("tabla IDF: se necesitan 2 o más duraciones crecientes y positivas");
    }
    Ok(())
}

/// Tabla IDF desde texto: `duración[min] intensidad[mm/h]` por línea, con los
/// mismos separadores que [`parse_series`].
pub fn parse_idf_table(text: &str) -> HsResult<Idf> {
    let v = parse_pairs(text)?;
    check_table(&v)?;
    Ok(Idf::Table(v))
}

/// Bloques alternos (Chow, Maidment y Mays, 1988, §14.4). `peak` ∈ [0,1] es
/// la posición relativa del bloque máximo.
pub fn alternating_blocks(
    idf: &Idf,
    t_years: f64,
    duration_min: f64,
    step_min: f64,
    peak: f64,
) -> HsResult<Hyetograph> {
    if !(step_min > 0.0 && duration_min >= step_min) {
        return bad("la duración debe ser mayor o igual al intervalo");
    }
    if !(0.0..=1.0).contains(&peak) {
        return bad("la posición del pico debe estar entre 0 y 1");
    }
    let n = (duration_min / step_min).round() as usize;
    if (n as f64 * step_min - duration_min).abs() > 1e-6 * duration_min {
        return bad("la duración debe ser múltiplo del intervalo");
    }
    if n > 100_000 {
        return bad("demasiados intervalos");
    }
    let mut blocks = Vec::with_capacity(n);
    let mut prev = 0.0;
    for k in 1..=n {
        let d = k as f64 * step_min;
        let depth = idf.intensity(d, t_years)? * d / 60.0; // mm
        if depth < prev {
            return bad(format!(
                "la IDF da menos lámina a {d} min que a la duración anterior"
            ));
        }
        blocks.push(depth - prev);
        prev = depth;
    }
    blocks.sort_by(|a, b| b.total_cmp(a));
    // El máximo en su posición; el resto alterna derecha/izquierda.
    let pk = ((n - 1) as f64 * peak).round() as usize;
    let mut out = vec![0.0; n];
    let mut it = blocks.into_iter();
    out[pk] = it.next().unwrap_or(0.0);
    let (mut l, mut r) = (pk, pk + 1);
    let mut right = true;
    for b in it {
        if (right && r < n) || l == 0 {
            out[r] = b;
            r += 1;
        } else {
            l -= 1;
            out[l] = b;
        }
        right = !right;
    }
    Hyetograph::new(
        (0..=n).map(|k| k as f64 * step_min * 60.0).collect(),
        out.iter().map(|d| d * MM / (step_min * 60.0)).collect(),
    )
}

/// Lluvia de intensidad uniforme.
pub fn uniform(depth_mm: f64, duration_min: f64) -> HsResult<Hyetograph> {
    if !duration_min.is_finite() || duration_min <= 0.0 {
        return bad("duración inválida");
    }
    Hyetograph::new(
        vec![0.0, duration_min * 60.0],
        vec![depth_mm / (duration_min / 60.0) * MM_H],
    )
}

/// Significado de la segunda columna de un archivo de lluvia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesKind {
    /// mm/h desde ese instante hasta el siguiente.
    IntensityMmH,
    /// mm caídos desde ese instante hasta el siguiente.
    IncrementalMm,
    /// mm acumulados hasta ese instante.
    CumulativeMm,
}

/// Lee `tiempo[min] valor` por línea, separado por `;`, tabulación, espacios
/// o coma. Con `;` o tabulación se acepta coma decimal. En intensidad e
/// incremental, el último intervalo dura lo mismo que el anterior.
pub fn parse_series(text: &str, kind: SeriesKind) -> HsResult<Hyetograph> {
    let pts = parse_pairs(text)?;
    if pts[0].0 < 0.0 || pts.windows(2).any(|w| w[1].0 <= w[0].0) {
        return bad("los tiempos deben ser crecientes y no negativos");
    }
    let n = pts.len();
    let mut edges: Vec<f64> = pts.iter().map(|p| p.0 * 60.0).collect();
    let mut inten = Vec::with_capacity(n);
    if kind == SeriesKind::CumulativeMm {
        if pts.windows(2).any(|w| w[1].1 < w[0].1) || pts[0].1 < 0.0 {
            return bad("la lluvia acumulada no puede decrecer");
        }
        if pts[0].1 > 0.0 {
            if pts[0].0 == 0.0 {
                return bad("la lluvia acumulada en t = 0 debe ser 0");
            }
            edges.insert(0, 0.0);
            inten.push(pts[0].1 * MM / edges[1]);
        }
        for w in pts.windows(2) {
            inten.push((w[1].1 - w[0].1) * MM / ((w[1].0 - w[0].0) * 60.0));
        }
    } else {
        edges.push(2.0 * edges[n - 1] - edges[n - 2]);
        for (k, p) in pts.iter().enumerate() {
            inten.push(match kind {
                SeriesKind::IntensityMmH => p.1 * MM_H,
                _ => p.1 * MM / (edges[k + 1] - edges[k]),
            });
        }
    }
    Hyetograph::new(edges, inten)
}

/// Dos números por línea; se admite una línea de encabezado y comentarios #.
fn parse_pairs(text: &str) -> HsResult<Vec<(f64, f64)>> {
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let mut header_allowed = true;
    for (k, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = if line.contains([';', '\t']) {
            line.replace(',', ".")
        } else {
            line.replace(',', " ")
        };
        let f: Vec<&str> = line
            .split(|c: char| c == ';' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        let nums: Option<Vec<f64>> = f.iter().map(|s| s.parse().ok()).collect();
        match nums.as_deref() {
            Some([t, v]) if t.is_finite() && v.is_finite() => pts.push((*t, *v)),
            // Un encabezado no empieza con un número: «0;n/d» es un dato malo.
            None if header_allowed && f[0].parse::<f64>().is_err() => {}
            _ => {
                return bad(format!(
                    "línea {}: se esperaban dos números (tiempo en min y valor)",
                    k + 1
                ));
            }
        }
        header_allowed = false;
    }
    if pts.len() < 2 {
        return bad("se necesitan al menos dos filas de datos");
    }
    Ok(pts)
}
