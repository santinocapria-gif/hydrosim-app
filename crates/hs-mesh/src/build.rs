//! Construcción de la malla: terreno, dominio, edificios, materiales y bordes.

use crate::{BoundaryFace, Grid, MAX_LEVEL, Side};
use hs_core::{HsError, HsResult};
use hs_gis::Raster;
use hs_model::vector::{Geometry, Vertex};
use hs_vector::algo::{closest_on_segment, dist};
use rayon::prelude::*;

/// Tope de celdas: el solver usa unos 400 bytes por celda.
pub const MAX_CELLS: usize = 20_000_000;

/// Submuestras por lado para medir cuánto de una celda ocupa un edificio.
const SUB: usize = 4;

/// Datos ya resueltos, todos en el CRS del terreno.
pub struct MeshInput<'a> {
    pub dem: &'a Raster,
    pub cell_size: f64,
    /// Polígono del dominio; `None` = todo el terreno.
    pub domain: Option<&'a Geometry>,
    pub buildings: Vec<&'a Geometry>,
    pub crests: Vec<Crest<'a>>,
    /// Manning por índice de material.
    pub manning: Vec<f64>,
    pub default_material: u16,
    /// Polígonos y material; los últimos pisan a los primeros.
    pub zones: Vec<(Vec<&'a Geometry>, u16)>,
    /// Una por condición de borde: una línea alcanza las caras del contorno a
    /// menos de una celda; un polígono, las que encierra.
    pub boundaries: Vec<&'a Geometry>,
    /// Asignar el resto del contorno a la condición `boundaries.len()`.
    pub perimeter: bool,
    /// Agrandar celdas donde el detalle no hace falta; `None` = malla uniforme.
    pub coarsen: Option<Coarsen<'a>>,
}

/// Cordón, muro o terraplén más angosto que la celda, dibujado como línea. Las
/// celdas que cruza suben hasta su coronamiento: el promedio lo borraría. Las
/// celdas forman una barrera sin huecos de una celda de ancho.
#[derive(Debug, Clone, Copy)]
pub struct Crest<'a> {
    pub line: &'a Geometry,
    /// Altura sobre el terreno (m); `None`: vale la cota de los vértices.
    pub above: Option<f64>,
}

/// Qué queda a la resolución fina al agrandar celdas, además de lo que exige
/// [`Grid::coarsen`].
pub struct Coarsen<'a> {
    /// Celdas hasta 2, 4 u 8 veces más grandes (1, 2 o 3).
    pub levels: u8,
    /// Desnivel que se puede perder dentro de una celda grande (m).
    pub relief: f64,
    /// Polígonos donde todas las celdas son finas.
    pub detail: Vec<&'a Geometry>,
    /// Puntos cuya celda es fina: bocas de la red.
    pub points: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshReport {
    pub active: usize,
    /// Celdas activas que tendría la malla uniforme.
    pub uniform: usize,
    /// Celdas ocupadas por edificios.
    pub blocked: usize,
    /// Edificios dentro del dominio que no llegan a ocupar ninguna celda.
    pub lost_buildings: usize,
    /// Celdas del dominio sin datos de terreno.
    pub no_terrain: usize,
    /// Celdas que subieron hasta el coronamiento de una línea.
    pub raised: usize,
    /// Líneas dentro del dominio que quedan enteras por debajo del terreno.
    pub buried_crests: usize,
    /// Área de techo cuya lluvia no llega a ninguna celda (m²).
    pub lost_roof_m2: f64,
    /// Caras por condición de borde; la última es el resto del contorno.
    pub faces: Vec<usize>,
}

fn bad<T>(m: impl Into<String>) -> HsResult<T> {
    Err(HsError::InvalidInput(m.into()))
}

fn rings(g: &Geometry) -> Vec<&[Vertex]> {
    match g {
        Geometry::Polygon { exterior, holes } => std::iter::once(exterior.as_slice())
            .chain(holes.iter().map(Vec::as_slice))
            .collect(),
        _ => Vec::new(),
    }
}

/// Llama `f` con cada celda cuyo centro cae dentro del polígono (regla
/// par-impar), por barrido de filas. `origin` es la esquina noroeste.
fn fill(
    g: &Geometry,
    origin: [f64; 2],
    dx: f64,
    (nx, ny): (usize, usize),
    mut f: impl FnMut(usize, usize),
) {
    let Some(b) = g.bounds() else { return };
    let row = |y: f64| ((origin[1] - y) / dx).clamp(0.0, ny as f64) as usize;
    let rings = rings(g);
    let mut cuts = Vec::new();
    for j in row(b[3])..(row(b[1]) + 1).min(ny) {
        let y = origin[1] - (j as f64 + 0.5) * dx;
        cuts.clear();
        for r in &rings {
            for k in 0..r.len() {
                let (p, q) = (r[k], r[(k + 1) % r.len()]);
                if (p[1] > y) != (q[1] > y) {
                    cuts.push(p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]));
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        // Primera columna con centro en x o a su derecha.
        let col = |x: f64| ((x - origin[0]) / dx - 0.5).ceil().clamp(0.0, nx as f64) as usize;
        for w in cuts.chunks_exact(2) {
            for i in col(w[0])..col(w[1]) {
                f(i, j);
            }
        }
    }
}

/// ¿La condición dibujada como `g` alcanza el punto `p`?
fn reaches(g: &Geometry, p: [f64; 2], tol: f64) -> bool {
    match g {
        Geometry::LineString(v) => v
            .windows(2)
            .any(|w| dist(closest_on_segment(p, w[0], w[1]).0, p) <= tol),
        Geometry::Polygon { .. } => {
            rings(g)
                .iter()
                .filter(|r| hs_vector::algo::point_in_ring(p, r))
                .count()
                % 2
                == 1
        }
        Geometry::Point(_) => false,
    }
}

pub fn build(m: &MeshInput) -> HsResult<(Grid, MeshReport)> {
    let dx = m.cell_size;
    let dem = m.dem;
    if !(dx.is_finite() && dx > 0.0) {
        return bad("tamaño de celda inválido");
    }
    if dem.geo.is_rotated() {
        return bad("terreno rotado: reproyectalo antes de mallar");
    }
    if !dem.crs.as_ref().is_some_and(|c| c.is_metric_projected()) {
        return bad("el terreno debe estar en un CRS proyectado en metros");
    }
    if let Some(d) = m.domain
        && !matches!(d, Geometry::Polygon { .. })
    {
        return bad("el dominio debe ser un polígono");
    }

    // Extensión: el terreno, recortado al dominio en múltiplos de la celda.
    let (x0, y0, x1, y1) = dem.bounds();
    let mut origin = [x0, y1];
    let mut end = [x1, y0];
    if let Some(b) = m.domain.and_then(Geometry::bounds) {
        if b[0] >= x1 || b[2] <= x0 || b[1] >= y1 || b[3] <= y0 {
            return bad("el dominio no se superpone con el terreno");
        }
        origin[0] += ((b[0] - x0) / dx).floor().max(0.0) * dx;
        origin[1] -= ((y1 - b[3]) / dx).floor().max(0.0) * dx;
        end = [end[0].min(b[2]), end[1].max(b[1])];
    }
    let count = |l: f64| (l / dx - 1e-9).ceil().max(1.0);
    let (cols, rows) = (count(end[0] - origin[0]), count(origin[1] - end[1]));
    if cols * rows > MAX_CELLS as f64 {
        return bad(format!(
            "la malla tendría {:.0} millones de celdas (máximo {}): agrandá la celda o achicá el dominio",
            cols * rows / 1e6,
            MAX_CELLS / 1_000_000
        ));
    }
    let (nx, ny) = (cols as usize, rows as usize);
    let n = nx * ny;
    let mut g = Grid {
        nx,
        ny,
        dx,
        origin,
        z: vec![0.0; n],
        active: vec![m.domain.is_none(); n],
        manning: vec![0.0; n],
        material: vec![m.default_material; n],
        rain_factor: vec![1.0; n],
        faces: Vec::new(),
        blocks: None,
    };
    let mut report = MeshReport::default();
    if let Some(d) = m.domain {
        fill(d, origin, dx, (nx, ny), |i, j| g.active[j * nx + i] = true);
    }

    // Cota: promedio del terreno dentro de la celda.
    let k = (dx / dem.cell_size() - 1e-9).ceil().max(1.0) as usize;
    let off = |i: usize| ((i as f64 + 0.5) / k as f64 - 0.5) * dx;
    report.no_terrain =
        g.z.par_chunks_mut(nx)
            .zip(g.active.par_chunks_mut(nx))
            .enumerate()
            .map(|(j, (z, active))| {
                let y = origin[1] - (j as f64 + 0.5) * dx;
                let mut missing = 0;
                for i in 0..nx {
                    if !active[i] {
                        continue;
                    }
                    let x = origin[0] + (i as f64 + 0.5) * dx;
                    let (mut sum, mut valid) = (0.0, 0);
                    for s in 0..k * k {
                        if let Some(z) = dem.sample_bilinear(x + off(s % k), y + off(s / k)) {
                            sum += z;
                            valid += 1;
                        }
                    }
                    if valid * 2 >= k * k {
                        z[i] = sum / valid as f64;
                    } else {
                        active[i] = false;
                        missing += 1;
                    }
                }
                missing
            })
            .sum();

    let crests = raise(&mut g, m, &mut report);

    // Edificios: bloquean las celdas que ocupan en al menos la mitad.
    let mut cover = vec![0u16; n];
    let mut touched = Vec::with_capacity(m.buildings.len());
    for b in &m.buildings {
        let mut cells = std::collections::BTreeSet::new();
        fill(b, origin, dx / SUB as f64, (nx * SUB, ny * SUB), |i, j| {
            let c = (j / SUB) * nx + i / SUB;
            if g.active[c] {
                cover[c] |= 1 << ((j % SUB) * SUB + i % SUB);
                cells.insert(c);
            }
        });
        touched.push(cells);
    }
    let blocked: Vec<bool> = cover
        .iter()
        .map(|c| c.count_ones() as usize * 2 >= SUB * SUB)
        .collect();
    report.blocked = blocked.iter().filter(|b| **b).count();
    report.lost_buildings = touched
        .iter()
        .filter(|t| !t.is_empty() && !t.iter().any(|c| blocked[*c]))
        .count();
    for (a, b) in g.active.iter_mut().zip(&blocked) {
        *a &= !b;
    }
    report.lost_roof_m2 = spread_roofs(&mut g, &blocked);

    for (polygons, material) in &m.zones {
        for p in polygons {
            fill(p, origin, dx, (nx, ny), |i, j| {
                g.material[j * nx + i] = *material
            });
        }
    }
    for c in 0..n {
        let Some(v) = m.manning.get(g.material[c] as usize) else {
            return bad("índice de material sin Manning");
        };
        g.manning[c] = *v;
    }

    report.faces = vec![0; m.boundaries.len() + 1];
    for c in 0..n {
        if !g.active[c] {
            continue;
        }
        for side in Side::ALL {
            if g.neighbor(c, side).is_some() {
                continue;
            }
            let (di, dj) = side.offset();
            let (i, j) = ((c % nx) as i64 + di, (c / nx) as i64 + dj);
            let inside = i >= 0 && j >= 0 && i < nx as i64 && j < ny as i64;
            if inside && blocked[j as usize * nx + i as usize] {
                continue; // fachada, no contorno del dominio
            }
            let [x, y] = g.center(c);
            let p = [x + di as f64 * dx / 2.0, y - dj as f64 * dx / 2.0];
            let found = m.boundaries.iter().position(|b| reaches(b, p, dx));
            let index = found.or(m.perimeter.then_some(m.boundaries.len()));
            if let Some(b) = index {
                report.faces[b] += 1;
                g.faces.push(BoundaryFace {
                    cell: c as u32,
                    side,
                    boundary: b as u16,
                });
            }
        }
    }
    report.uniform = g.active_cells();
    if let Some(m) = &m.coarsen {
        g = coarsen(&g, m, &crests)?;
    }
    report.active = g.active_cells();
    g.validate()?;
    Ok((g, report))
}

/// Celdas que cruza una línea, en orden, y el mayor valor de `z` en cada una.
/// Quedan las justas para que no haya paso de un lado al otro: el agua sólo
/// cruza por los lados de las celdas, así que alcanza con que se toquen en
/// diagonal.
fn trace(
    line: &[Vertex],
    closed: bool,
    (origin, dx): ([f64; 2], f64),
    z: impl Fn([f64; 2], f64) -> Option<f64>,
) -> Vec<([i64; 2], Option<f64>)> {
    let mut path: Vec<([i64; 2], Option<f64>)> = Vec::new();
    let next = |k: usize| line[(k + 1) % line.len()];
    let count = line.len() - usize::from(!closed);
    for (k, a) in line.iter().enumerate().take(count) {
        let b = next(k);
        let steps = (dist([a[0], a[1]], [b[0], b[1]]) / dx * 16.0)
            .ceil()
            .max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let at = |k: usize| a[k] + t * (b[k] - a[k]);
            let p = [at(0), at(1)];
            let cell = [
                ((p[0] - origin[0]) / dx).floor() as i64,
                ((origin[1] - p[1]) / dx).floor() as i64,
            ];
            let z = z(p, at(2));
            if let Some(last) = path.last_mut()
                && last.0 == cell
            {
                last.1 = [last.1, z].into_iter().flatten().reduce(f64::max);
                continue;
            }
            let touches = |q: &[i64; 2]| q.iter().zip(cell).all(|(q, c)| (q - c).abs() <= 1);
            if path.len() >= 2 && touches(&path[path.len() - 2].0) {
                path.pop();
            }
            path.push((cell, z));
        }
    }
    path
}

/// Sube las celdas que cruzan las líneas. Devuelve cuáles son.
fn raise(g: &mut Grid, m: &MeshInput, report: &mut MeshReport) -> Vec<usize> {
    let mut crossed = std::collections::BTreeSet::new();
    for crest in &m.crests {
        let lines: Vec<(&[Vertex], bool)> = match crest.line {
            Geometry::Point(_) => continue,
            Geometry::LineString(v) => vec![(v, false)],
            Geometry::Polygon { .. } => rings(crest.line).into_iter().map(|r| (r, true)).collect(),
        };
        let top = |p: [f64; 2], z: f64| match crest.above {
            None => Some(z),
            Some(h) => m.dem.sample_bilinear(p[0], p[1]).map(|z| z + h),
        };
        let (mut inside, mut higher) = (false, false);
        for (line, closed) in lines.into_iter().filter(|l| l.0.len() >= 2) {
            for (cell, z) in trace(line, closed, (g.origin, g.dx), top) {
                let c = g.cell_at(cell[0], cell[1]).filter(|c| g.active[*c]);
                let (Some(c), Some(z)) = (c, z) else { continue };
                inside = true;
                if z > g.z[c] {
                    g.z[c] = z;
                    higher = true;
                    crossed.insert(c);
                }
            }
        }
        report.buried_crests += usize::from(inside && !higher);
    }
    report.raised = crossed.len();
    crossed.into_iter().collect()
}

fn coarsen(g: &Grid, m: &Coarsen, crests: &[usize]) -> HsResult<Grid> {
    if m.levels > MAX_LEVEL {
        return bad("las celdas pueden ser a lo sumo 8 veces más grandes que las finas");
    }
    if !(m.relief.is_finite() && m.relief >= 0.0) {
        return bad("el desnivel que se puede perder debe ser positivo o cero");
    }
    let mut detail = vec![false; g.len()];
    for c in crests {
        detail[*c] = true;
    }
    for p in &m.detail {
        fill(p, g.origin, g.dx, (g.nx, g.ny), |i, j| {
            detail[j * g.nx + i] = true;
        });
    }
    // Un polígono más chico que una celda puede no encerrar ningún centro.
    let corners = m.detail.iter().flat_map(|p| rings(p)).flatten();
    for p in m
        .points
        .iter()
        .copied()
        .chain(corners.map(|v| [v[0], v[1]]))
    {
        if let Some(c) = g.cell_near(p, 1.0) {
            detail[c] = true;
        }
    }
    Ok(g.coarsen(m.levels, m.relief, &detail))
}

/// La lluvia sobre cada grupo de celdas de edificio se reparte por igual entre
/// las celdas libres que lo rodean. Devuelve el área que no tiene adónde ir.
fn spread_roofs(g: &mut Grid, blocked: &[bool]) -> f64 {
    let mut seen = vec![false; g.len()];
    let mut lost = 0;
    for start in 0..g.len() {
        if !blocked[start] || seen[start] {
            continue;
        }
        let (mut stack, mut cells) = (vec![start], 0usize);
        let mut around = std::collections::BTreeSet::new();
        seen[start] = true;
        while let Some(c) = stack.pop() {
            cells += 1;
            for side in Side::ALL {
                if let Some(k) = g.neighbor(c, side) {
                    around.insert(k);
                    continue;
                }
                let (di, dj) = side.offset();
                let (i, j) = ((c % g.nx) as i64 + di, (c / g.nx) as i64 + dj);
                if i < 0 || j < 0 || i >= g.nx as i64 || j >= g.ny as i64 {
                    continue;
                }
                let k = j as usize * g.nx + i as usize;
                if blocked[k] && !seen[k] {
                    seen[k] = true;
                    stack.push(k);
                }
            }
        }
        if around.is_empty() {
            lost += cells;
        }
        for k in &around {
            g.rain_factor[*k] += cells as f64 / around.len() as f64;
        }
    }
    lost as f64 * g.fine_area()
}
