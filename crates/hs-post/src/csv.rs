//! Tablas para planilla: punto y coma, coma decimal y marca UTF-8, como las
//! abre Excel con la configuración regional de Argentina.

use crate::Section;
use hs_core::HsResult;
use hs_simulation::Run;
use std::path::{Path, PathBuf};

pub enum Cell {
    Text(String),
    Number(f64),
}

impl From<&str> for Cell {
    fn from(s: &str) -> Self {
        Self::Text(s.into())
    }
}

impl From<f64> for Cell {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}

fn show(c: &Cell) -> String {
    match c {
        Cell::Number(v) if v.is_nan() => String::new(),
        // Los errores de volumen son del orden de 1e-16.
        Cell::Number(v) if *v != 0.0 && v.abs() < 1e-6 => format!("{v:.3E}").replace('.', ","),
        Cell::Number(v) => {
            let s = format!("{v:.6}");
            let s = s.trim_end_matches('0').trim_end_matches('.');
            s.replace('.', ",")
        }
        Cell::Text(t) => {
            // Una planilla tomaría como fórmula un nombre que empiece así.
            let risky = t.starts_with(['=', '+', '@', '-']);
            let t = format!("{}{t}", if risky { "'" } else { "" });
            if t.contains([';', '"', '\n', '\r']) {
                format!("\"{}\"", t.replace('"', "\"\""))
            } else {
                t
            }
        }
    }
}

pub fn write(path: &Path, header: &[&str], rows: &[Vec<Cell>]) -> HsResult<()> {
    let mut o = String::from('\u{feff}');
    let head: Vec<String> = header.iter().map(|h| show(&(*h).into())).collect();
    o += &head.join(";");
    o += "\r\n";
    for r in rows {
        o += &r.iter().map(show).collect::<Vec<_>>().join(";");
        o += "\r\n";
    }
    Ok(std::fs::write(path, o)?)
}

/// Copia las tablas de la corrida a `dir` con ese formato, más el resumen de la
/// red y, por sección, el caudal estimado y el perfil de máximos. Devuelve los
/// archivos escritos.
pub fn export_run(run: &Run, sections: &[Section], dir: &Path) -> HsResult<Vec<PathBuf>> {
    use hs_simulation::results::{EXCHANGE_FILE, FLOWS_FILE, LEVELS_FILE, SERIES_FILE};
    std::fs::create_dir_all(dir)?;
    let mut out = Vec::new();
    let mut save = |name: &str, header: &[&str], rows: &[Vec<Cell>]| -> HsResult<()> {
        let path = dir.join(name);
        write(&path, header, rows)?;
        out.push(path);
        Ok(())
    };
    for file in [SERIES_FILE, LEVELS_FILE, FLOWS_FILE, EXCHANGE_FILE] {
        if !run.dir.join(file).exists() {
            continue;
        }
        let (head, cols) = run.table(file)?;
        let n = cols.first().map_or(0, Vec::len);
        let rows: Vec<Vec<Cell>> = (0..n)
            .map(|k| cols.iter().map(|c| c[k].into()).collect())
            .collect();
        let head: Vec<&str> = head.iter().map(String::as_str).collect();
        save(file, &head, &rows)?;
    }
    if let Some(n) = &run.summary.network {
        let rows: Vec<Vec<Cell>> = n
            .nodes
            .iter()
            .map(|k| {
                vec![
                    k.name.as_str().into(),
                    k.invert.into(),
                    k.rim.into(),
                    k.max_level.into(),
                    (k.rim - k.max_level).into(),
                    k.flooded.into(),
                ]
            })
            .collect();
        save(
            "red_nodos_resumen.csv",
            &[
                "nodo",
                "fondo_m",
                "tapa_m",
                "nivel_maximo_m",
                "revancha_m",
                "rebalse_m3",
            ],
            &rows,
        )?;
        let rows: Vec<Vec<Cell>> = n
            .links
            .iter()
            .map(|k| {
                vec![
                    k.name.as_str().into(),
                    k.max_flow.into(),
                    k.max_fill.map_or(f64::NAN, |f| 100.0 * f).into(),
                ]
            })
            .collect();
        save(
            "red_tramos_resumen.csv",
            &["tramo", "caudal_maximo_m3s", "llenado_maximo_pct"],
            &rows,
        )?;
    }
    if !sections.is_empty() {
        let flows = sections
            .iter()
            .map(|s| crate::discharge(run, &s.points))
            .collect::<HsResult<Vec<_>>>()?;
        let head: Vec<String> = std::iter::once("tiempo_s".to_string())
            .chain(
                sections
                    .iter()
                    .map(|s| format!("{} (m3/s, estimado)", s.name)),
            )
            .collect();
        let rows: Vec<Vec<Cell>> = (0..flows[0].len())
            .map(|k| {
                std::iter::once(flows[0][k].0.into())
                    .chain(flows.iter().map(|f| f[k].1.into()))
                    .collect()
            })
            .collect();
        let head: Vec<&str> = head.iter().map(String::as_str).collect();
        save("secciones_caudal.csv", &head, &rows)?;
    }
    for (k, s) in sections.iter().enumerate() {
        let p = crate::profile(run, &s.points, crate::When::Max)?;
        let rows: Vec<Vec<Cell>> = (0..p.pieces.len())
            .map(|i| {
                vec![
                    p.pieces[i].from.into(),
                    p.pieces[i].to.into(),
                    p.bed[i].into(),
                    p.depth[i].into(),
                    p.speed[i].into(),
                ]
            })
            .collect();
        save(
            &format!("seccion_{:02}_perfil_maximo.csv", k + 1),
            &[
                "desde_m",
                "hasta_m",
                "fondo_m",
                "tirante_maximo_m",
                "velocidad_maxima_m_s",
            ],
            &rows,
        )?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_survive_a_spreadsheet() {
        assert_eq!(show(&0.5.into()), "0,5");
        assert_eq!(show(&1200.0.into()), "1200");
        assert_eq!(show(&0.0.into()), "0");
        assert_eq!(show(&(-1.5e-16).into()), "-1,500E-16");
        assert_eq!(show(&f64::NAN.into()), "");
        assert_eq!(show(&"a;b".into()), "\"a;b\"");
        assert_eq!(show(&"=1+1".into()), "'=1+1");
        assert_eq!(show(&"=A1;2".into()), "\"'=A1;2\"");
    }
}
