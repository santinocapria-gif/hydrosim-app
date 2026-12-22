//! `hs-cad`: lectura de DXF y DWG con `acadrust` (MPL-2.0, Rust puro) y
//! conversión a geometría vectorial en planta.
//!
//! Qué se convierte (en espacio modelo, con bloques explotados):
//! - LWPOLYLINE / POLYLINE 2D (con arcos por *bulge*) → línea o polígono si
//!   está cerrada o su primer y último vértice coinciden.
//! - POLYLINE 3D → línea o polígono con Z del origen.
//! - LINE → línea; ARC → línea discretizada; CIRCLE → polígono; POINT → punto.
//! - INSERT → se explota la definición del bloque (anidamiento ≤ 8).
//!
//! Lo demás (texto, cotas, sombreados, splines, elipses, sólidos, mallas) se
//! **omite y se informa** por tipo. No se arman polígonos a partir de líneas
//! sueltas: eso queda para la edición manual.

use std::collections::BTreeMap;
use std::path::Path;

use acadrust::entities::EntityType;
use acadrust::types::{Transform, Vector3};
use acadrust::{CadDocument, DwgReader, DxfReader};
use hs_core::{HsError, HsResult};
use hs_model::vector::{FeatureClass, Geometry, VectorLayer, Vertex};
use hs_vector::algo::{arc_points, bulge_points};
use hs_vector::validate::{Issue, extent};

/// Elemento leído del CAD, en unidades del dibujo.
#[derive(Debug, Clone, PartialEq)]
pub struct CadEntity {
    pub layer: String,
    pub geometry: Geometry,
    pub has_z: bool,
}

/// Resumen por capa CAD.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerSummary {
    pub polygons: usize,
    pub lines: usize,
    pub points: usize,
}

/// Dibujo leído.
#[derive(Debug, Clone)]
pub struct CadDrawing {
    /// Formato y versión, p. ej. "DWG AC1032".
    pub format: String,
    /// Variable INSUNITS del encabezado.
    pub insunits: i16,
    pub entities: Vec<CadEntity>,
    pub layers: BTreeMap<String, LayerSummary>,
    /// Entidades omitidas por tipo.
    pub skipped: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
}

/// Nombre y factor a metros de INSUNITS. `None` si es "sin unidad" o
/// desconocido: el usuario debe indicarlo.
pub fn insunits_to_meters(code: i16) -> Option<(&'static str, f64)> {
    Some(match code {
        1 => ("pulgadas", 0.0254),
        2 => ("pies", 0.3048),
        4 => ("milímetros", 0.001),
        5 => ("centímetros", 0.01),
        6 => ("metros", 1.0),
        7 => ("kilómetros", 1000.0),
        10 => ("yardas", 0.9144),
        14 => ("decímetros", 0.1),
        21 => ("pies topográficos EE. UU.", 1200.0 / 3937.0),
        _ => return None,
    })
}

/// Lee un DXF o DWG según la extensión. `arc_tol` es la flecha máxima al
/// discretizar arcos, en unidades del dibujo.
pub fn read_cad(path: &Path, arc_tol: f64) -> HsResult<CadDrawing> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let cad = |e: acadrust::DxfError| {
        HsError::InvalidInput(format!("no se pudo leer {}: {e}", path.display()))
    };
    let (doc, fmt) = match ext.as_str() {
        "dxf" => (
            DxfReader::from_file(path)
                .map_err(cad)?
                .read()
                .map_err(cad)?,
            "DXF",
        ),
        "dwg" => (
            DwgReader::from_file(path)
                .map_err(cad)?
                .read()
                .map_err(cad)?,
            "DWG",
        ),
        _ => {
            return Err(HsError::InvalidInput(format!(
                "extensión no soportada: .{ext} (se espera .dxf o .dwg)"
            )));
        }
    };
    let mut d = read_document(&doc, arc_tol);
    d.format = format!("{fmt} {:?}", doc.version);
    tracing::info!(
        "CAD {}: {} elementos, {} capas, omitidos {:?}",
        path.display(),
        d.entities.len(),
        d.layers.len(),
        d.skipped
    );
    Ok(d)
}

/// Convierte un documento ya leído.
pub fn read_document(doc: &CadDocument, arc_tol: f64) -> CadDrawing {
    let mut d = CadDrawing {
        format: String::new(),
        insunits: doc.header.insertion_units,
        entities: Vec::new(),
        layers: BTreeMap::new(),
        skipped: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let tol = if arc_tol > 0.0 { arc_tol } else { 0.01 };
    for e in doc.model_space_entities() {
        convert(doc, e, tol, 0, &mut d);
    }
    // Polilíneas "cerradas" sin área (p. ej. 2 vértices, o colineales) son
    // trazos: se importan como líneas en vez de descartarse.
    let mut demoted = 0usize;
    for e in &mut d.entities {
        if let Geometry::Polygon { exterior, holes } = &e.geometry
            && holes.is_empty()
            && exterior.len() >= 2
            && is_degenerate(&e.geometry)
        {
            let mut v = exterior.clone();
            if v.len() > 2 {
                v.push(v[0]);
            }
            let line = Geometry::LineString(v);
            if !is_degenerate(&line) {
                e.geometry = line;
                demoted += 1;
            }
        }
    }
    if demoted > 0 {
        d.warnings.push(format!(
            "{demoted} polilíneas cerradas sin área se importaron como líneas"
        ));
    }
    let mut invalid: BTreeMap<&'static str, usize> = BTreeMap::new();
    d.entities.retain(|e| {
        let bad = is_degenerate(&e.geometry);
        if bad {
            *invalid.entry(e.geometry.kind_label()).or_default() += 1;
        }
        !bad
    });
    if !invalid.is_empty() {
        let s: Vec<String> = invalid.iter().map(|(k, n)| format!("{n} {k}")).collect();
        d.warnings.push(format!(
            "No se importaron entidades degeneradas en planta (longitud o área nula, p. ej. dibujadas en un plano vertical): {}",
            s.join(", ")
        ));
    }
    for e in &d.entities {
        let s = d.layers.entry(e.layer.clone()).or_default();
        match e.geometry {
            Geometry::Point(_) => s.points += 1,
            Geometry::LineString(_) => s.lines += 1,
            Geometry::Polygon { .. } => s.polygons += 1,
        }
    }
    if insunits_to_meters(d.insunits).is_none() {
        d.warnings.push(format!(
            "el dibujo no declara unidades reconocibles (INSUNITS={}); indicá la escala a metros",
            d.insunits
        ));
    }
    d
}

/// Geometría sin extensión en planta: línea de longitud nula, polígono de
/// área nula o con menos de 3 vértices, coordenadas no finitas.
fn is_degenerate(g: &Geometry) -> bool {
    if let Geometry::LineString(v) = g
        && v.len() >= 2
        && v.iter().all(|p| p[0] == v[0][0] && p[1] == v[0][1])
    {
        return true;
    }
    extent(g).iter().any(|i| {
        matches!(
            i,
            Issue::NonFinite | Issue::TooFewVertices { .. } | Issue::ZeroArea
        )
    })
}

const MAX_BLOCK_DEPTH: usize = 8;

fn skip(d: &mut CadDrawing, what: &str) {
    *d.skipped.entry(what.to_string()).or_default() += 1;
}

/// Matriz del algoritmo de eje arbitrario de AutoCAD (OCS → WCS).
fn ocs_to_wcs(normal: Vector3, p: [f64; 3]) -> [f64; 3] {
    let len = (normal.x * normal.x + normal.y * normal.y + normal.z * normal.z).sqrt();
    if len == 0.0 {
        return p;
    }
    let n = [normal.x / len, normal.y / len, normal.z / len];
    if (n[2] - 1.0).abs() < 1e-12 {
        return p;
    }
    let ax = if n[0].abs() < 1.0 / 64.0 && n[1].abs() < 1.0 / 64.0 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let x = norm(cross(ax, n));
    let y = norm(cross(n, x));
    [
        x[0] * p[0] + y[0] * p[1] + n[0] * p[2],
        x[1] * p[0] + y[1] * p[1] + n[1] * p[2],
        x[2] * p[0] + y[2] * p[1] + n[2] * p[2],
    ]
}

/// Polilínea 2D en OCS con *bulges* → vértices WCS. Si `closed`, incluye el
/// arco de cierre y no repite el primer vértice.
fn bulged(
    pts: &[([f64; 2], f64)],
    closed: bool,
    elevation: f64,
    normal: Vector3,
    tol: f64,
) -> Vec<Vertex> {
    let n = pts.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (p, b) = pts[i];
        out.push(ocs_to_wcs(normal, [p[0], p[1], elevation]));
        let next = if i + 1 < n {
            Some(pts[i + 1].0)
        } else if closed {
            Some(pts[0].0)
        } else {
            None
        };
        if let Some(q) = next {
            for m in bulge_points(p, q, b, tol) {
                out.push(ocs_to_wcs(normal, [m[0], m[1], elevation]));
            }
        }
    }
    out
}

/// Línea o polígono según cierre explícito o coincidencia de extremos.
fn line_or_polygon(mut v: Vec<Vertex>, closed: bool) -> Geometry {
    let coincident = v.len() > 3 && {
        let (a, b) = (v[0], v[v.len() - 1]);
        a[0] == b[0] && a[1] == b[1]
    };
    if coincident {
        v.pop();
    }
    if closed || coincident {
        Geometry::Polygon {
            exterior: v,
            holes: Vec::new(),
        }
    } else {
        Geometry::LineString(v)
    }
}

fn v3(p: Vector3) -> Vertex {
    [p.x, p.y, p.z]
}

fn convert(doc: &CadDocument, e: &EntityType, tol: f64, depth: usize, d: &mut CadDrawing) {
    let layer = e.common().layer.clone();
    let mut push = |geometry: Geometry, has_z: bool| {
        d.entities.push(CadEntity {
            layer: layer.clone(),
            geometry,
            has_z,
        })
    };
    match e {
        EntityType::Point(p) => push(Geometry::Point(v3(p.location)), true),
        EntityType::Line(l) => push(
            Geometry::LineString(vec![v3(l.start), v3(l.end)]),
            l.start.z != 0.0 || l.end.z != 0.0,
        ),
        EntityType::LwPolyline(p) => {
            let pts: Vec<_> = p
                .vertices
                .iter()
                .map(|v| ([v.location.x, v.location.y], v.bulge))
                .collect();
            let v = bulged(&pts, p.is_closed, p.elevation, p.normal, tol);
            push(line_or_polygon(v, p.is_closed), false);
        }
        EntityType::Polyline2D(p) => {
            if p.flags.bits() & (16 | 64) != 0 {
                return skip(d, "POLYLINE (malla)");
            }
            let pts: Vec<_> = p
                .vertices
                .iter()
                .map(|v| ([v.location.x, v.location.y], v.bulge))
                .collect();
            let closed = p.flags.is_closed();
            let v = bulged(&pts, closed, p.elevation, p.normal, tol);
            push(line_or_polygon(v, closed), false);
        }
        EntityType::Polyline3D(p) => {
            let v: Vec<Vertex> = p.vertices.iter().map(|v| v3(v.position)).collect();
            push(line_or_polygon(v, p.is_closed()), true);
        }
        EntityType::Polyline(p) => {
            if p.flags.bits() & (16 | 64) != 0 {
                return skip(d, "POLYLINE (malla)");
            }
            let v: Vec<Vertex> = p.vertices.iter().map(|v| v3(v.location)).collect();
            push(line_or_polygon(v, p.flags.is_closed()), true);
        }
        EntityType::Circle(c) => {
            let mut pts = arc_points([0.0, 0.0], c.radius, 0.0, std::f64::consts::TAU, tol);
            pts.pop(); // el último coincide con el primero
            let ocs_c = ocs_center(c.center);
            let v = pts
                .iter()
                .map(|p| ocs_to_wcs(c.normal, [ocs_c[0] + p[0], ocs_c[1] + p[1], ocs_c[2]]))
                .collect();
            push(
                Geometry::Polygon {
                    exterior: v,
                    holes: Vec::new(),
                },
                false,
            );
        }
        EntityType::Arc(a) => {
            let turn = (a.end_angle - a.start_angle).rem_euclid(std::f64::consts::TAU);
            let sweep = if turn > 0.0 {
                turn
            } else {
                std::f64::consts::TAU
            };
            let ocs_c = ocs_center(a.center);
            let v = arc_points(
                [0.0, 0.0],
                a.radius,
                a.start_angle,
                a.start_angle + sweep,
                tol,
            )
            .iter()
            .map(|p| ocs_to_wcs(a.normal, [ocs_c[0] + p[0], ocs_c[1] + p[1], ocs_c[2]]))
            .collect();
            push(Geometry::LineString(v), false);
        }
        EntityType::Insert(ins) => {
            if depth >= MAX_BLOCK_DEPTH {
                d.warnings.push(format!(
                    "bloque {} anidado a más de {MAX_BLOCK_DEPTH} niveles: no se explotó",
                    ins.block_name
                ));
                return skip(d, "INSERT (anidamiento excesivo)");
            }
            // El punto base del bloque cae en el punto de inserción; `explode`
            // supone que es el origen.
            let base = doc
                .block_records
                .get(&ins.block_name)
                .map_or(Vector3::ZERO, |b| {
                    match doc.get_entity(b.block_entity_handle) {
                        Some(EntityType::Block(e)) => e.base_point,
                        _ => b.base_point,
                    }
                });
            let to_base = Transform::from_translation(base * -1.0);
            let block: Vec<EntityType> = doc
                .entities_in_block(&ins.block_name)
                .cloned()
                .map(|mut e| {
                    if base != Vector3::ZERO {
                        e.as_entity_mut().apply_transform(&to_base);
                    }
                    e
                })
                .collect();
            if block.is_empty() {
                return skip(d, "INSERT (bloque vacío o inexistente)");
            }
            for child in ins.explode(&block) {
                convert(doc, &child, tol, depth + 1, d);
            }
        }
        other => skip(d, entity_name(other)),
    }
}

/// CIRCLE/ARC guardan el centro en OCS (código DXF 10); test
/// `mirrored_circle_uses_ocs` lo verifica con un DXF escrito a mano.
fn ocs_center(c: Vector3) -> [f64; 3] {
    [c.x, c.y, c.z]
}

fn entity_name(e: &EntityType) -> &'static str {
    match e {
        EntityType::Text(_) | EntityType::MText(_) => "Texto",
        EntityType::Dimension(_) => "Cota",
        EntityType::Hatch(_) => "Sombreado (HATCH)",
        EntityType::Spline(_) => "Spline",
        EntityType::Ellipse(_) => "Elipse",
        EntityType::Solid(_) | EntityType::Face3D(_) => "Sólido/3DFACE",
        EntityType::AttributeDefinition(_) | EntityType::AttributeEntity(_) => "Atributo",
        EntityType::Leader(_) | EntityType::MultiLeader(_) => "Directriz",
        EntityType::Viewport(_) => "Ventana gráfica",
        EntityType::Ray(_) | EntityType::XLine(_) => "Línea infinita",
        EntityType::MLine(_) => "MLINE",
        _ => "Otro",
    }
}

/// Sugerencia de clase por nombre de capa (sólo sugerencia; el usuario
/// confirma en el diálogo).
pub fn guess_class(layer: &str) -> FeatureClass {
    let l = layer.to_lowercase();
    let has = |ks: &[&str]| ks.iter().any(|k| l.contains(k));
    // Palabra entera: «barrio» no es un río.
    let word = |ks: &[&str]| {
        l.split(|c: char| !c.is_alphanumeric())
            .any(|w| ks.contains(&w))
    };
    if has(&["edif", "build", "constr", "casa", "vivienda", "bldg"]) {
        FeatureClass::Building
    } else if has(&["calle", "street", "calzada", "vereda", "road", "pavim"]) {
        FeatureClass::Street
    } else if has(&["canal", "cauce", "arroyo", "zanja", "cuneta", "channel"])
        || word(&["rio", "río", "rios", "ríos"])
    {
        FeatureClass::Channel
    } else if has(&[
        "cordon",
        "cordón",
        "quiebre",
        "break",
        "talud",
        "terraplen",
        "terraplén",
    ]) {
        FeatureClass::Breakline
    } else if has(&["limite", "límite", "borde", "boundary", "dominio"]) {
        FeatureClass::Boundary
    } else {
        FeatureClass::Unclassified
    }
}

/// Opciones de importación elegidas por el usuario.
#[derive(Debug, Clone)]
pub struct ImportOptions {
    /// Factor de unidades del dibujo a unidades del CRS.
    pub scale: f64,
    /// Clase por capa CAD; capas ausentes o en `None` no se importan.
    pub layer_classes: BTreeMap<String, Option<FeatureClass>>,
}

/// Crea la capa vectorial del proyecto a partir del dibujo.
pub fn to_vector_layer(
    drawing: &CadDrawing,
    name: &str,
    crs_label: String,
    crs_wkt: String,
    opts: &ImportOptions,
) -> VectorLayer {
    let mut layer = VectorLayer::new(name, crs_label, crs_wkt);
    layer.unit_scale = opts.scale;
    let s = opts.scale;
    let scale = |v: &Vertex| [v[0] * s, v[1] * s, v[2] * s];
    let mut excluded = 0usize;
    for e in &drawing.entities {
        let Some(Some(class)) = opts.layer_classes.get(&e.layer) else {
            excluded += 1;
            continue;
        };
        let geometry = match &e.geometry {
            Geometry::Point(p) => Geometry::Point(scale(p)),
            Geometry::LineString(v) => Geometry::LineString(v.iter().map(scale).collect()),
            Geometry::Polygon { exterior, holes } => Geometry::Polygon {
                exterior: exterior.iter().map(scale).collect(),
                holes: holes
                    .iter()
                    .map(|h| h.iter().map(scale).collect())
                    .collect(),
            },
        };
        layer.push(*class, e.layer.clone(), geometry, e.has_z);
    }
    let r = &mut layer.import_report;
    r.push(format!("Formato: {}", drawing.format));
    r.push(format!(
        "Unidades: INSUNITS={} · escala aplicada ×{}",
        drawing.insunits, opts.scale
    ));
    r.push(format!(
        "{} elementos importados; {} en capas excluidas",
        layer.features.len(),
        excluded
    ));
    for (k, n) in &drawing.skipped {
        r.push(format!("Omitido: {n} × {k}"));
    }
    r.extend(drawing.warnings.iter().cloned());
    layer
}

/// Carpeta del paquete donde se guardan copias literales de los CAD.
pub const CAD_DIR: &str = "cad";

/// Copia el CAD de origen a `<raíz>/cad/source/<id>/` en sólo lectura y
/// devuelve la ruta relativa a la raíz del paquete.
pub fn store_source(root: &Path, layer_id: &str, src: &Path) -> HsResult<String> {
    let name = src
        .file_name()
        .ok_or_else(|| HsError::InvalidInput("ruta sin nombre".into()))?;
    let rel = Path::new(CAD_DIR).join("source").join(layer_id).join(name);
    let dest = root.join(&rel);
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::copy(src, &dest)?;
    let mut perm = std::fs::metadata(&dest)?.permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&dest, perm)?;
    Ok(rel.to_string_lossy().replace('\\', "/"))
}
