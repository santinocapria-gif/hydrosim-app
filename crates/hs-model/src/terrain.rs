//! Metadatos de terreno. Los datos raster viven en archivos del paquete
//! `.hsim` (`terrain/`); aquí sólo se guarda lo necesario para encontrarlos,
//! verificarlos y reconstruir su historia.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Capa de terreno raster.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainLayer {
    pub id: Uuid,
    pub name: String,
    /// `None` = importado desde un archivo externo (original, inmutable).
    /// `Some(id)` = derivado de otra capa mediante `operations`.
    pub derived_from: Option<Uuid>,
    /// Archivo de origen tal como lo eligió el usuario (sólo informativo).
    pub source_path: String,
    /// Copia literal del archivo de origen dentro del paquete (relativa al paquete),
    /// sólo para capas importadas. Nunca se modifica.
    pub source_copy: Option<String>,
    /// GeoTIFF de trabajo normalizado (relativo al paquete).
    pub raster_file: String,
    /// SHA-256 del GeoTIFF de trabajo, para detectar modificaciones externas.
    pub sha256: String,
    pub crs_wkt: Option<String>,
    pub crs_label: String,
    /// `true` si el CRS lo eligió el usuario porque el archivo no lo declaraba.
    pub crs_assigned_by_user: bool,
    pub width: usize,
    pub height: usize,
    /// Transformación afín GDAL.
    pub geo_transform: [f64; 6],
    pub z_min: f64,
    pub z_max: f64,
    pub nodata_cells: usize,
    pub created_utc: DateTime<Utc>,
    /// Operaciones aplicadas sobre `derived_from` para obtener esta capa.
    pub operations: Vec<TerrainOperation>,
    /// Advertencias detectadas al importar (texto para el usuario).
    pub warnings: Vec<String>,
}

impl TerrainLayer {
    pub fn cell_size(&self) -> f64 {
        self.geo_transform[1].abs()
    }

    pub fn is_original(&self) -> bool {
        self.derived_from.is_none()
    }
}

/// Operación registrada sobre el terreno. Cada variante guarda sus parámetros
/// completos para que la operación sea reproducible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TerrainOperation {
    /// Reproyección bilineal a otro CRS.
    Reproject {
        target_crs_label: String,
        target_crs_wkt: String,
        cell_size: f64,
    },
    /// Interpolación de puntos topográficos mediante TIN (Delaunay) a raster.
    TinFromPoints {
        point_count: usize,
        cell_size: f64,
        max_edge: Option<f64>,
    },
}

impl TerrainOperation {
    pub fn describe(&self) -> String {
        match self {
            Self::Reproject {
                target_crs_label,
                cell_size,
                ..
            } => {
                format!("Reproyección a {target_crs_label}, celda {cell_size} m (bilineal)")
            }
            Self::TinFromPoints {
                point_count,
                cell_size,
                max_edge,
            } => {
                let lim = max_edge
                    .map(|m| format!(", arista máx. {m} m"))
                    .unwrap_or_default();
                format!("TIN de {point_count} puntos → raster de {cell_size} m{lim}")
            }
        }
    }
}
