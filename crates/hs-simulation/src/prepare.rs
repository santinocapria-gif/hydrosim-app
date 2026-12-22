//! Del modelo del proyecto a los datos del solver.

use hs_core::{HsError, HsResult};
use hs_coupling::Layout;
use hs_gis::{Crs, Raster, crs::transform};
use hs_mesh::{Coarsen, Crest, Grid, MeshInput, MeshReport};
use hs_model::Project;
use hs_model::hydrology::Hyetograph;
use hs_model::network::Network;
use hs_model::surface::{BoundaryCondition, FeatureRef, SurfaceModel};
use hs_model::vector::{FeatureClass, Geometry, VectorLayer, Vertex};
use hs_surface::SurfaceMaterial;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

/// Parte de las celdas desde la que agrandar no ahorra tiempo: cada paso cuesta
/// más por celda (caso `bloques` de la validación: 42 % de las celdas, 41 % del
/// tiempo; 80 %, 130 %).
const COARSE_WORTH: f64 = 0.6;

/// Lo necesario para correr un modelo, sin depender del archivo de proyecto:
/// se guarda junto a los resultados para poder repetir la corrida.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// Carpeta del proyecto, donde están los rasters de terreno.
    pub root: PathBuf,
    pub project: Project,
    pub model: Uuid,
    /// Depende de la computadora, no del modelo.
    #[serde(default)]
    pub processor: Processor,
}

/// Dónde se hacen los pasos hidráulicos.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Processor {
    #[default]
    Cpu,
    /// Placa de video; si no puede, la CPU, con una advertencia.
    Gpu,
}

impl Job {
    /// Copia del proyecto sólo lo que usa el modelo.
    pub fn new(root: PathBuf, project: &Project, model: Uuid) -> HsResult<Self> {
        project.validate()?;
        let m = project
            .surface_models
            .iter()
            .find(|m| m.id == model)
            .ok_or_else(|| HsError::InvalidInput("el modelo 2D no existe".into()))?;
        let layers: Vec<Uuid> = m.layers().collect();
        let detailed =
            |v: &VectorLayer| m.coarsening.is_some() && v.count(FeatureClass::Detail) > 0;
        let mut p = Project::new(project.info.name.clone());
        p.info = project.info.clone();
        p.terrains = project.terrains.clone();
        p.vectors = project
            .vectors
            .iter()
            .filter(|v| layers.contains(&v.id) || detailed(v))
            .cloned()
            .collect();
        p.materials = project.materials.clone();
        p.storms = project
            .storms
            .iter()
            .filter(|s| Some(s.id) == m.storm)
            .cloned()
            .collect();
        p.networks = project
            .networks
            .iter()
            .filter(|n| Some(n.id) == m.network)
            .cloned()
            .collect();
        p.surface_models = vec![m.clone()];
        Ok(Self {
            root,
            project: p,
            model,
            processor: Processor::Cpu,
        })
    }

    pub fn surface_model(&self) -> HsResult<&SurfaceModel> {
        self.project
            .surface_models
            .iter()
            .find(|m| m.id == self.model)
            .ok_or_else(|| HsError::InvalidInput("el modelo 2D no existe".into()))
    }
}

/// Modelo listo para integrar.
pub struct Prepared {
    pub grid: Grid,
    pub report: MeshReport,
    pub crs: Option<Crs>,
    pub boundaries: Vec<BoundaryCondition>,
    pub boundary_names: Vec<String>,
    pub materials: Vec<SurfaceMaterial>,
    pub rain: Option<Hyetograph>,
    pub network: Option<PreparedNetwork>,
    pub warnings: Vec<String>,
}

/// Red ubicada en la malla.
pub struct PreparedNetwork {
    /// En el CRS de la malla.
    pub network: Network,
    pub layout: Layout,
    /// Paso de la red (s).
    pub step_s: f64,
}

pub fn prepare(job: &Job) -> HsResult<Prepared> {
    let m = job.surface_model()?;
    let p = &job.project;
    let terrain = p
        .terrains
        .iter()
        .find(|t| t.id == m.terrain)
        .ok_or_else(|| HsError::InvalidInput("el terreno del modelo no existe".into()))?;
    let dem = hs_terrain::load_raster(&job.root, terrain)?;
    prepare_on(job, &dem)
}

/// Igual que [`prepare`] con el terreno ya cargado.
pub fn prepare_on(job: &Job, dem: &Raster) -> HsResult<Prepared> {
    let m = job.surface_model()?;
    m.validate()?;
    let p = &job.project;
    let mut warnings = Vec::new();
    let Some(crs) = &dem.crs else {
        return Err(HsError::InvalidInput("el terreno no tiene CRS".into()));
    };
    let layers = p
        .vectors
        .iter()
        .map(|l| layer_to_crs(l, crs, &mut warnings))
        .collect::<HsResult<Vec<_>>>()?;
    let layer = |id: Uuid| {
        layers
            .iter()
            .find(|l| l.id == id)
            .ok_or_else(|| HsError::InvalidInput("el modelo usa una capa que ya no existe".into()))
    };
    let feature = |r: FeatureRef, what: &str| {
        layer(r.layer)?
            .feature(r.feature)
            .map(|f| &f.geometry)
            .ok_or_else(|| HsError::InvalidInput(format!("{what}: el elemento ya no existe")))
    };
    let polygons = |id: Uuid, class: FeatureClass| -> HsResult<Vec<&Geometry>> {
        Ok(layer(id)?
            .features
            .iter()
            .filter(|f| f.class == class && matches!(f.geometry, Geometry::Polygon { .. }))
            .map(|f| &f.geometry)
            .collect())
    };
    let material = |id: Uuid| {
        p.materials
            .iter()
            .position(|k| k.id == id)
            .map(|k| k as u16)
            .ok_or_else(|| HsError::InvalidInput("el modelo usa un material inexistente".into()))
    };

    let mut buildings = Vec::new();
    for id in &m.building_layers {
        buildings.extend(polygons(*id, FeatureClass::Building)?);
    }
    let mut crests = Vec::new();
    for c in &m.crests {
        let l = layer(c.layer)?;
        let lines = || {
            l.features.iter().filter(|f| {
                f.class == FeatureClass::Breakline && !matches!(f.geometry, Geometry::Point(_))
            })
        };
        let flat = lines().filter(|f| !f.has_z).count();
        if c.height_m.is_none() && flat > 0 {
            return Err(HsError::InvalidInput(format!(
                "la capa '{}' tiene {flat} líneas de quiebre sin cota: indicá la altura del cordón o muro sobre el terreno",
                l.name
            )));
        }
        if lines().next().is_none() {
            warnings.push(format!(
                "La capa '{}' no tiene líneas de clase {}: no agrega cordones ni muros.",
                l.name,
                FeatureClass::Breakline.label()
            ));
        }
        crests.extend(lines().map(|f| Crest {
            line: &f.geometry,
            above: c.height_m,
        }));
    }
    let mut zones = Vec::new();
    for z in &m.zones {
        let polys = polygons(z.layer, z.class)?;
        if polys.is_empty() {
            warnings.push(format!(
                "La capa '{}' no tiene polígonos de clase {}: esa zona no cambia nada.",
                layer(z.layer)?.name,
                z.class.label()
            ));
        }
        zones.push((polys, material(z.material)?));
    }
    let mut lines = Vec::new();
    for b in &m.boundaries {
        lines.push(feature(b.line, &format!("borde '{}'", b.name))?);
    }
    let network =
        m.network
            .map(|id| {
                let n =
                    p.networks.iter().find(|n| n.id == id).ok_or_else(|| {
                        HsError::InvalidInput("la red del modelo no existe".into())
                    })?;
                n.validate_to_run()
                    .map_err(|e| HsError::InvalidInput(format!("red '{}': {e}", n.name)))?;
                network_to_crs(n, crs, &mut warnings)
            })
            .transpose()?;
    let coarsen = m.coarsening.map(|c| Coarsen {
        levels: c.levels,
        relief: c.relief_m,
        detail: layers
            .iter()
            .flat_map(|l| &l.features)
            .filter(|f| f.class == FeatureClass::Detail)
            .map(|f| &f.geometry)
            .collect(),
        points: network.iter().flat_map(places).collect(),
    });
    let (grid, report) = hs_mesh::build(&MeshInput {
        dem,
        cell_size: m.cell_size,
        domain: m.domain.map(|d| feature(d, "dominio")).transpose()?,
        buildings,
        crests,
        manning: p.materials.iter().map(|m| m.manning_n).collect(),
        default_material: material(m.default_material)?,
        zones,
        boundaries: lines,
        perimeter: m.perimeter.is_some(),
        coarsen,
    })?;

    for (b, n) in m.boundaries.iter().zip(&report.faces) {
        if *n == 0 {
            return Err(HsError::InvalidInput(format!(
                "el borde '{}' no toca el contorno del dominio (o ese tramo ya es de otro borde): acercá la línea a menos de una celda o encerrá el tramo con un polígono",
                b.name
            )));
        }
    }
    if m.cell_size < dem.cell_size() * 0.999 {
        warnings.push(format!(
            "Celda de {} m menor que la del terreno ({:.3} m): no agrega detalle topográfico.",
            m.cell_size,
            dem.cell_size()
        ));
    }
    let used_cells = report.active as f64 / report.uniform.max(1) as f64;
    if m.coarsening.is_some() && used_cells > COARSE_WORTH {
        warnings.push(format!(
            "Las celdas más grandes sólo bajan la cantidad al {:.0} %: la corrida puede tardar más que con todas iguales.",
            100.0 * used_cells
        ));
    }
    if report.no_terrain > 0 {
        warnings.push(format!(
            "{} celdas del dominio no tienen datos de terreno y quedaron afuera.",
            report.no_terrain
        ));
    }
    if report.lost_buildings > 0 {
        warnings.push(format!(
            "{} edificios son más chicos que la celda y no bloquean el flujo.",
            report.lost_buildings
        ));
    }
    if report.buried_crests > 0 {
        warnings.push(format!(
            "{} cordones o muros quedan por debajo del terreno y no cambian nada: revisá su cota.",
            report.buried_crests
        ));
    }
    if let Some(w) = narrowest_street(&layers).filter(|w| *w < STREET_CELLS * m.cell_size) {
        warnings.push(format!(
            "La calle más angosta mide {w:.1} m, unas {:.1} celdas de ancho. Con menos de {STREET_CELLS} se pierden el cordón y la cuneta.",
            w / m.cell_size
        ));
    }
    if report.lost_roof_m2 > 0.0 {
        warnings.push(format!(
            "La lluvia de {:.0} m² de techos sin celdas libres alrededor no entra al modelo.",
            report.lost_roof_m2
        ));
    }
    let used: std::collections::BTreeSet<u16> = (0..grid.len())
        .filter(|c| grid.active[*c])
        .map(|c| grid.material[c])
        .collect();
    for k in used {
        let mat = &p.materials[k as usize];
        if mat.source.trim().is_empty() {
            warnings.push(format!("El material '{}' no indica su fuente.", mat.name));
        }
    }
    let rain = m
        .storm
        .and_then(|id| p.storms.iter().find(|s| s.id == id))
        .map(|s| s.hyetograph.clone());
    if let Some(h) = &rain
        && h.duration_s() > m.duration_s
    {
        warnings.push("La simulación termina antes que la tormenta.".into());
    }
    let network = network
        .map(|n| network_on(n, m, &grid, &mut warnings))
        .transpose()?;
    let network_has_water = network.as_ref().is_some_and(|n| {
        n.network
            .nodes
            .iter()
            .any(|k| k.inflow.is_some() || k.initial_depth > 0.0)
    });
    if rain.is_none()
        && !network_has_water
        && !m.boundaries.iter().any(|b| {
            matches!(
                b.condition,
                BoundaryCondition::Discharge(_) | BoundaryCondition::Stage(_)
            )
        })
    {
        return Err(HsError::InvalidInput(
            "el modelo no tiene agua: elegí una tormenta, un borde con caudal o nivel, o una red con caudales externos"
                .into(),
        ));
    }
    if m.boundaries.is_empty() && m.perimeter.is_none() {
        warnings.push("Todo el contorno es pared: el agua no puede salir del dominio.".into());
    }
    Ok(Prepared {
        grid,
        report,
        crs: Some(crs.clone()),
        boundary_names: m
            .boundaries
            .iter()
            .map(|b| b.name.clone())
            .chain(m.perimeter.as_ref().map(|_| "Resto del contorno".into()))
            .collect(),
        boundaries: m
            .boundaries
            .iter()
            .map(|b| b.condition.clone())
            .chain(m.perimeter.clone())
            .collect(),
        materials: p
            .materials
            .iter()
            .map(|m| SurfaceMaterial {
                infiltration: m.infiltration,
                depression_m: m.depression_m,
            })
            .collect(),
        rain,
        network,
        warnings,
    })
}

/// Celdas a lo ancho de una calle por debajo de las cuales se avisa: una por
/// cuneta y dos de calzada.
const STREET_CELLS: f64 = 4.0;

/// Ancho medio (m) de la calle más angosta dibujada como polígono. El de una
/// franja larga es el doble del área sobre el perímetro.
fn narrowest_street(layers: &[VectorLayer]) -> Option<f64> {
    layers
        .iter()
        .flat_map(|l| &l.features)
        .filter(|f| f.class == FeatureClass::Street)
        .filter_map(|f| {
            let Geometry::Polygon { exterior, holes } = &f.geometry else {
                return None;
            };
            let around = |r: &Vec<Vertex>| {
                let ends = [r[r.len() - 1], r[0]];
                hs_vector::algo::length(r) + hs_vector::algo::length(&ends)
            };
            let rings = std::iter::once(exterior).chain(holes);
            let perimeter: f64 = rings.filter(|r| r.len() > 2).map(around).sum();
            let width: f64 = 2.0 * hs_vector::algo::polygon_area(exterior, holes) / perimeter;
            width.is_finite().then_some(width)
        })
        .min_by(f64::total_cmp)
}

/// Dónde la red puede intercambiar agua con la superficie.
fn places(n: &Network) -> impl Iterator<Item = [f64; 2]> {
    let inlets = n.inlets.iter().map(|i| i.position);
    inlets.chain(n.nodes.iter().map(|k| k.position))
}

/// `n` ya está en el CRS de la malla.
fn network_on(
    n: Network,
    m: &SurfaceModel,
    grid: &Grid,
    warnings: &mut Vec<String>,
) -> HsResult<PreparedNetwork> {
    let layout = hs_coupling::layout(&n, grid)?;
    warnings.extend(layout.warnings.iter().cloned());
    if layout.connections.is_empty() && layout.outfalls.is_empty() {
        warnings.push(format!(
            "La red '{}' no tiene ninguna boca en el dominio: corre sin intercambiar agua con la superficie.",
            n.name
        ));
    }
    let stable = hs_coupling::stable_step(&n);
    let step_s = m.network_step_s.unwrap_or(stable);
    if step_s > 2.0 * stable {
        warnings.push(format!(
            "El paso de la red ({step_s} s) es mayor que el recomendado ({stable:.2} s): puede oscilar o perder volumen."
        ));
    }
    Ok(PreparedNetwork {
        network: n,
        layout,
        step_s,
    })
}

/// Capa en el CRS del terreno, transformando los vértices si hace falta.
pub fn layer_to_crs(
    l: &VectorLayer,
    target: &Crs,
    warnings: &mut Vec<String>,
) -> HsResult<VectorLayer> {
    let mut l = l.clone();
    let from = Crs::from_user_input(&l.crs_wkt)
        .map_err(|e| HsError::InvalidInput(format!("capa '{}': CRS ilegible ({e})", l.name)))?;
    if from.same_as(target)? {
        return Ok(l);
    }
    warnings.push(format!(
        "La capa '{}' se transformó de {} a {}.",
        l.name,
        from.label(),
        target.label()
    ));
    for f in &mut l.features {
        let mut rings: Vec<&mut [Vertex]> = match &mut f.geometry {
            Geometry::Point(p) => vec![std::slice::from_mut(p)],
            Geometry::LineString(v) => vec![v],
            Geometry::Polygon { exterior, holes } => std::iter::once(exterior.as_mut_slice())
                .chain(holes.iter_mut().map(Vec::as_mut_slice))
                .collect(),
        };
        for r in &mut rings {
            let mut xs: Vec<f64> = r.iter().map(|v| v[0]).collect();
            let mut ys: Vec<f64> = r.iter().map(|v| v[1]).collect();
            transform(&from, target, &mut xs, &mut ys)?;
            for (v, (x, y)) in r.iter_mut().zip(xs.into_iter().zip(ys)) {
                (v[0], v[1]) = (x, y);
            }
        }
    }
    Ok(l)
}

/// Red en el CRS del terreno; las cotas no cambian.
pub fn network_to_crs(n: &Network, target: &Crs, warnings: &mut Vec<String>) -> HsResult<Network> {
    let mut n = n.clone();
    let from = Crs::from_user_input(&n.crs_wkt)
        .map_err(|e| HsError::InvalidInput(format!("red '{}': CRS ilegible ({e})", n.name)))?;
    if !from.same_as(target)? {
        let points = |n: &mut Network, f: &mut dyn FnMut(&mut [f64; 2])| {
            n.nodes.iter_mut().for_each(|k| f(&mut k.position));
            n.inlets.iter_mut().for_each(|i| f(&mut i.position));
        };
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        points(&mut n, &mut |p| {
            xs.push(p[0]);
            ys.push(p[1]);
        });
        transform(&from, target, &mut xs, &mut ys)?;
        let mut moved = xs.into_iter().zip(ys);
        points(&mut n, &mut |p| {
            let (x, y) = moved.next().expect("mismos puntos");
            *p = [x, y];
        });
        warnings.push(format!(
            "La red '{}' se transformó de {} a {}; las cotas no cambian.",
            n.name,
            from.label(),
            target.label()
        ));
    }
    Ok(n)
}
