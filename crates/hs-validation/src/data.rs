//! Datos de referencia. Los de licencia abierta están en `validation/data`;
//! los demás se bajan a `validation/external` (ver `validation/README.md`).

use crate::series::Series;
use anyhow::{Context, Result, bail};
use hs_gis::{GeoTransform, Raster};
use hs_model::surface::TimeSeries;
use hs_model::vector::Vertex;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Carpeta `validation` del repositorio.
pub fn root() -> PathBuf {
    std::env::var_os("HYDROSIM_VALIDATION")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../validation"))
}

pub fn data(name: &str) -> PathBuf {
    root().join("data").join(name)
}

pub fn external(name: &str) -> PathBuf {
    root().join("external").join(name)
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("no se pudo leer {}", path.display()))
}

/// Tabla de texto con encabezado: columnas numéricas separadas por coma o
/// blancos. Lo que no es número queda en NaN.
pub fn table(path: &Path) -> Result<(Vec<String>, Vec<Vec<f64>>)> {
    let text = read(path)?;
    let split = |l: &str| -> Vec<String> {
        if l.contains(',') {
            l.split(',').map(|s| s.trim().to_string()).collect()
        } else {
            l.split_whitespace().map(str::to_string).collect()
        }
    };
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = split(lines.next().context("archivo vacío")?);
    let rows = lines
        .map(|l| {
            split(l)
                .iter()
                .map(|v| v.parse().unwrap_or(f64::NAN))
                .collect()
        })
        .collect();
    Ok((header, rows))
}

/// Serie `tiempo (min), valor` llevada a segundos.
pub fn minutes(path: &Path) -> Result<TimeSeries> {
    let (_, rows) = table(path)?;
    let points = rows.iter().map(|r| (r[0] * 60.0, r[1])).collect();
    Ok(TimeSeries::new(points)?)
}

/// Puntos `id, x, y`.
pub fn points(path: &Path) -> Result<Vec<[f64; 2]>> {
    Ok(table(path)?.1.iter().map(|r| [r[1], r[2]]).collect())
}

/// Polígono `x, y` sin encabezado.
pub fn ring(path: &Path) -> Result<Vec<Vertex>> {
    read(path)?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (x, y) = l.split_once(',').context("falta la coma")?;
            Ok([x.trim().parse()?, y.trim().parse()?, 0.0])
        })
        .collect()
}

/// Niveles (`wl`) o tirantes (`h`) de cada motor: `motor → [serie del punto 1, …]`.
pub fn engines(path: &Path, field: &str) -> Result<BTreeMap<String, Vec<Series>>> {
    type Raw = BTreeMap<String, Vec<Option<f64>>>;
    let raw: BTreeMap<String, BTreeMap<String, Raw>> = serde_json::from_str(&read(path)?)?;
    raw.into_iter()
        .map(|(engine, mut p)| {
            let mut out = Vec::new();
            while let Some(mut r) = p.remove(&format!("P{}", out.len() + 1)) {
                let mut take = |k: &str| r.remove(k).with_context(|| format!("falta {k}"));
                let t = take("t")?.into_iter().map(|t| t.unwrap_or(f64::NAN));
                out.push(Series {
                    t: t.collect(),
                    v: take(field)?,
                });
            }
            if !p.is_empty() {
                bail!("puntos sin numerar en {engine}");
            }
            Ok((engine, out))
        })
        .collect()
}

pub fn raster(path: &Path) -> Result<Raster> {
    Ok(hs_gis::read_raster(path)
        .with_context(|| format!("no se pudo leer {}", path.display()))?
        .0)
}

/// Terreno plano en un CRS métrico cualquiera, para los casos sin relieve.
pub fn flat(x: f64, y: f64, cell: f64) -> Result<Raster> {
    let (w, h) = ((x / cell).ceil() as usize, (y / cell).ceil() as usize);
    Ok(Raster::new(
        w,
        h,
        GeoTransform::north_up(0.0, h as f64 * cell, cell),
        Some(hs_gis::Crs::from_epsg(27700)?),
        vec![0.0; w * h],
    )?)
}

/// `(suma SHA-256, dirección, destino)` de cada archivo externo.
fn manifest() -> Result<Vec<(String, String, String)>> {
    let mut base = String::new();
    let mut out = Vec::new();
    for l in read(&root().join("external.txt"))?.lines() {
        let l = l.trim();
        if let Some(b) = l.strip_prefix("base ") {
            base = b.into();
        } else if !l.is_empty() && !l.starts_with('#') {
            let mut f = l.split_whitespace();
            let (Some(sum), Some(from), Some(to)) = (f.next(), f.next(), f.next()) else {
                bail!("línea inválida en external.txt: {l}");
            };
            out.push((sum.into(), format!("{base}{from}"), to.into()));
        }
    }
    Ok(out)
}

fn sum(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let hash = Sha256::digest(&bytes);
    Some(hash.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn has_external() -> bool {
    manifest().is_ok_and(|m| m.iter().all(|(_, _, to)| external(to).is_file()))
}

/// Baja lo que falte y verifica todo contra su suma. Usa `curl`, que viene con
/// Windows 10.
pub fn fetch() -> Result<usize> {
    let mut fetched = 0;
    for (expected, url, to) in manifest()? {
        let path = external(&to);
        if sum(&path).as_ref() == Some(&expected) {
            continue;
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Con otro nombre hasta comprobarlo: una bajada cortada no queda como dato.
        let part = path.with_extension("part");
        let status = Command::new("curl")
            .args(["-sSfL", "--retry", "3", "-o"])
            .arg(&part)
            .arg(&url)
            .status()
            .context("no se pudo ejecutar curl")?;
        if !status.success() {
            bail!("no se pudo bajar {url}");
        }
        if sum(&part).as_ref() != Some(&expected) {
            std::fs::remove_file(&part)?;
            bail!("{url} no es el archivo esperado (suma distinta)");
        }
        std::fs::rename(&part, &path)?;
        fetched += 1;
    }
    Ok(fetched)
}
