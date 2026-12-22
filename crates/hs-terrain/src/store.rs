//! Importación y persistencia de capas de terreno en el paquete `.hsim`.

use hs_core::{HsError, HsResult};
use hs_gis::{Crs, Raster, read_raster, reproject, write_geotiff};
use hs_model::terrain::{TerrainLayer, TerrainOperation};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const TERRAIN_DIR: &str = "terrain";

fn sha256_file(p: &Path) -> HsResult<String> {
    let bytes = std::fs::read(p)?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn rel(p: &Path, root: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Archivos que acompañan a un raster con su mismo nombre base.
const SIDECARS: [&str; 12] = [
    "tfw", "tifw", "tiffw", "wld", "blw", "prj", "qpj", "xml", "ovr", "msk", "hdr", "stx",
];

/// Copia el archivo de origen y sus archivos auxiliares a `dest_dir`, y los
/// marca de sólo lectura.
fn copy_source(src: &Path, dest_dir: &Path) -> HsResult<PathBuf> {
    std::fs::create_dir_all(dest_dir)?;
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    // Un nombre suelto tiene como carpeta la cadena vacía.
    let parent = src
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let main = src
        .file_name()
        .ok_or_else(|| HsError::InvalidInput("ruta sin nombre".into()))?;
    let main_dest = dest_dir.join(main);
    for entry in std::fs::read_dir(parent)? {
        let p = entry?.path();
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        let is_main = p.file_name() == Some(main);
        let is_sidecar = name.starts_with(&format!("{stem}."))
            && p.extension()
                .is_some_and(|e| SIDECARS.iter().any(|s| e.eq_ignore_ascii_case(s)))
            && p.is_file();
        if is_main || is_sidecar {
            let d = dest_dir.join(&name);
            std::fs::copy(&p, &d)?;
            let mut perm = std::fs::metadata(&d)?.permissions();
            perm.set_readonly(true);
            std::fs::set_permissions(&d, perm)?;
        }
    }
    Ok(main_dest)
}

/// Datos de una capa nueva, salvo los derivados del raster.
struct NewLayer<'a> {
    id: Uuid,
    name: &'a str,
    source_path: String,
    source_copy: Option<String>,
    derived_from: Option<Uuid>,
    crs_assigned_by_user: bool,
    operations: Vec<TerrainOperation>,
    warnings: Vec<String>,
}

fn layer_from_raster(root: &Path, n: NewLayer<'_>, r: &Raster) -> HsResult<TerrainLayer> {
    let NewLayer {
        id,
        name,
        source_path,
        source_copy,
        derived_from,
        crs_assigned_by_user,
        operations,
        warnings,
    } = n;
    let file = root.join(TERRAIN_DIR).join(format!("{id}.tif"));
    write_geotiff(&file, r)?;
    let s = r.stats();
    Ok(TerrainLayer {
        id,
        name: name.to_string(),
        derived_from,
        source_path,
        source_copy,
        raster_file: rel(&file, root),
        sha256: sha256_file(&file)?,
        crs_wkt: r.crs.as_ref().map(|c| c.wkt.clone()),
        crs_label: r
            .crs
            .as_ref()
            .map(|c| c.label())
            .unwrap_or_else(|| "(sin CRS)".into()),
        crs_assigned_by_user,
        width: r.width,
        height: r.height,
        geo_transform: r.geo.to_gdal(),
        z_min: s.min,
        z_max: s.max,
        nodata_cells: s.nodata,
        created_utc: chrono::Utc::now(),
        operations,
        warnings,
    })
}

/// Importa un raster de terreno al paquete del proyecto en `root`.
///
/// Si el archivo no declara CRS, `assign_crs` es obligatorio (no se asume
/// ninguno). Si el archivo declara uno y además se pasa `assign_crs`, se
/// rechaza: para cambiar de sistema se debe reproyectar, no reasignar.
pub fn import_raster(
    root: &Path,
    src: &Path,
    name: &str,
    assign_crs: Option<Crs>,
) -> HsResult<(TerrainLayer, Raster)> {
    let (mut r, nodata_declared) = read_raster(src)?;
    let assigned = match (&r.crs, assign_crs) {
        (None, None) => {
            return Err(HsError::InvalidInput(
                "el archivo no declara sistema de coordenadas: elegí uno para importarlo".into(),
            ));
        }
        (None, Some(c)) => {
            r.crs = Some(c);
            true
        }
        (Some(_), Some(_)) => {
            return Err(HsError::InvalidInput(
                "el archivo ya declara un CRS; para cambiarlo usá reproyección".into(),
            ));
        }
        (Some(_), None) => false,
    };
    let mut warnings: Vec<String> = r
        .diagnose(nodata_declared)
        .iter()
        .map(|w| w.to_string())
        .collect();
    if assigned {
        warnings.insert(
            0,
            "CRS asignado manualmente (el archivo no lo declaraba).".into(),
        );
    }
    if r.geo.is_rotated() {
        return Err(HsError::InvalidInput(
            "rasters rotados no soportados".into(),
        ));
    }
    let id = Uuid::new_v4();
    let copy = copy_source(
        src,
        &root.join(TERRAIN_DIR).join("source").join(id.to_string()),
    )?;
    let layer = layer_from_raster(
        root,
        NewLayer {
            id,
            name,
            source_path: src.display().to_string(),
            source_copy: Some(rel(&copy, root)),
            derived_from: None,
            crs_assigned_by_user: assigned,
            operations: Vec::new(),
            warnings,
        },
        &r,
    )?;
    tracing::info!(id = %id, name, "terreno importado");
    Ok((layer, r))
}

/// Carga el raster de trabajo de una capa, verificando su integridad.
pub fn load_raster(root: &Path, layer: &TerrainLayer) -> HsResult<Raster> {
    let file = root.join(&layer.raster_file);
    let h = sha256_file(&file)?;
    if h != layer.sha256 {
        return Err(HsError::CorruptProject(format!(
            "el terreno '{}' fue modificado fuera de HYDROSIM (hash distinto)",
            layer.name
        )));
    }
    let (mut r, _) = read_raster(&file)?;
    // El CRS guardado en el proyecto es la referencia (puede ser asignado).
    if let Some(w) = &layer.crs_wkt {
        r.crs = Some(Crs::from_user_input(w)?);
    }
    Ok(r)
}

/// Crea una capa derivada reproyectando `parent`.
pub fn derive_reprojected(
    root: &Path,
    parent: &TerrainLayer,
    target: &Crs,
    cell_size: f64,
) -> HsResult<(TerrainLayer, Raster)> {
    let src = load_raster(root, parent)?;
    let out = reproject(&src, target, Some(cell_size))?;
    let mut warnings: Vec<String> = out.diagnose(true).iter().map(|w| w.to_string()).collect();
    if cell_size < parent.cell_size() * 0.999 {
        warnings.push(format!(
            "Celda de salida ({cell_size} m) menor que la del origen ({:.3}): no agrega información topográfica.",
            parent.cell_size()
        ));
    }
    let op = TerrainOperation::Reproject {
        target_crs_label: target.label(),
        target_crs_wkt: target.wkt.clone(),
        cell_size,
    };
    let name = format!(
        "{} → {}",
        parent.name,
        target
            .epsg
            .map(|c| format!("EPSG:{c}"))
            .unwrap_or(target.name.clone())
    );
    let layer = layer_from_raster(
        root,
        NewLayer {
            id: Uuid::new_v4(),
            name: &name,
            source_path: parent.source_path.clone(),
            source_copy: None,
            derived_from: Some(parent.id),
            crs_assigned_by_user: false,
            operations: vec![op],
            warnings,
        },
        &out,
    )?;
    Ok((layer, out))
}

/// Crea una capa (raíz) a partir de puntos topográficos mediante TIN.
pub fn derive_from_points(
    root: &Path,
    src: &Path,
    name: &str,
    crs: Crs,
    cell_size: f64,
    max_edge: Option<f64>,
) -> HsResult<(TerrainLayer, Raster)> {
    let pts = crate::points::read_points(src)?;
    let (r, repeated) = crate::tin::rasterize(&pts, crs, cell_size, max_edge)?;
    let id = Uuid::new_v4();
    let copy = copy_source(
        src,
        &root.join(TERRAIN_DIR).join("source").join(id.to_string()),
    )?;
    let op = TerrainOperation::TinFromPoints {
        point_count: pts.len(),
        cell_size,
        max_edge,
    };
    let mut warnings: Vec<String> = r.diagnose(true).iter().map(|w| w.to_string()).collect();
    warnings.insert(0, "Superficie interpolada linealmente (TIN) a partir de puntos: no es un relevamiento continuo.".into());
    if repeated > 0 {
        warnings.push(format!(
            "{repeated} puntos repiten las coordenadas de otro: se usó la última cota."
        ));
    }
    let layer = layer_from_raster(
        root,
        NewLayer {
            id,
            name,
            source_path: src.display().to_string(),
            source_copy: Some(rel(&copy, root)),
            derived_from: None,
            crs_assigned_by_user: true,
            operations: vec![op],
            warnings,
        },
        &r,
    )?;
    Ok((layer, r))
}
