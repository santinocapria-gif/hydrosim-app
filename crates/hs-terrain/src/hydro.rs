//! Análisis **topográfico** (etapa 1): depresiones, direcciones D8,
//! acumulación y cuencas. No es hidráulica: no hay caudales, velocidades ni
//! tiempos.
//!
//! Llenado por *priority-flood* (Barnes, Lehman y Mulla, 2014, *Computers &
//! Geosciences* 62). Direcciones D8 (O'Callaghan y Mark, 1984) sobre la
//! superficie llena; en zonas planas se sigue el orden del llenado, que
//! siempre conduce a una salida. El aporte se calcula además con D∞ (Tarboton,
//! 1997, *Water Resources Research* 33), que reparte cada celda entre las dos
//! que rodean su máxima pendiente: en las laderas no lo encauza en las ocho
//! direcciones de la grilla. Cauces y cuencas usan D8, que no los divide. El borde del DEM y las celdas junto a NoData
//! son salidas, y allí la pendiente se prolonga hacia afuera.

use hs_core::{HsError, HsResult};
use hs_gis::Raster;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

/// Celda sin receptor: drena fuera del DEM (o es NoData).
pub const NONE: u32 = u32::MAX;

/// Depresión cerrada del terreno.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Depression {
    pub area_m2: f64,
    pub volume_m3: f64,
    pub max_depth_m: f64,
    /// Cota de desborde.
    pub spill_m: f64,
    /// Punto más bajo (coordenadas del CRS).
    pub lowest: [f64; 2],
}

/// Resultado del análisis topográfico.
#[derive(Debug, Clone)]
pub struct FlowAnalysis {
    pub width: usize,
    pub height: usize,
    pub cell_area: f64,
    /// Terreno con depresiones llenas (NaN = sin dato).
    pub filled: Vec<f32>,
    /// Celda receptora, o [`NONE`].
    pub receiver: Vec<u32>,
    /// Celdas aguas arriba, incluida la propia (0 = sin dato).
    pub accumulation: Vec<u32>,
    /// Lo mismo con D∞.
    pub spread: Vec<f32>,
    /// Celdas ordenadas de aguas arriba a aguas abajo.
    order: Vec<u32>,
    /// De mayor a menor volumen.
    pub depressions: Vec<Depression>,
}

#[derive(PartialEq)]
struct Item {
    z: f32,
    seq: u64,
    cell: u32,
}
impl Eq for Item {}
impl Ord for Item {
    fn cmp(&self, o: &Self) -> Ordering {
        // Montículo de mínimos; a igual cota, primero el más antiguo.
        o.z.total_cmp(&self.z).then(o.seq.cmp(&self.seq))
    }
}
impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

const NB: [(i64, i64); 8] = [
    (1, 0),
    (0, 1),
    (-1, 0),
    (0, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -1),
];

fn neighbors(c: usize, w: usize, h: usize) -> impl Iterator<Item = (usize, bool)> {
    let (x, y) = ((c % w) as i64, (c / w) as i64);
    NB.iter().filter_map(move |(dx, dy)| {
        let (nx, ny) = (x + dx, y + dy);
        (nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64)
            .then(|| (ny as usize * w + nx as usize, *dx != 0 && *dy != 0))
    })
}

/// Mayor pendiente hacia fuera del terreno (borde o NoData), prolongando la
/// que hay entre la celda opuesta y `c`.
fn outward_slope(z: &[f32], c: usize, w: usize, h: usize, dx: f64, dy: f64) -> f64 {
    let at = |x: i64, y: i64| {
        (x >= 0 && y >= 0 && x < w as i64 && y < h as i64)
            .then(|| z[y as usize * w + x as usize])
            .filter(|v| !v.is_nan())
    };
    let (x, y) = ((c % w) as i64, (c / w) as i64);
    NB.iter()
        .filter(|(i, j)| at(x + i, y + j).is_none())
        .filter_map(|(i, j)| {
            let d = (*i as f64 * dx).hypot(*j as f64 * dy);
            at(x - i, y - j).map(|o| (o as f64 - z[c] as f64) / d)
        })
        .fold(0.0, f64::max)
}

/// Analiza el DEM. Requiere CRS proyectado en metros (áreas y volúmenes).
pub fn analyze(r: &Raster) -> HsResult<FlowAnalysis> {
    if !r.crs.as_ref().is_some_and(|c| c.is_metric_projected()) {
        return Err(HsError::InvalidInput(
            "el análisis necesita un terreno en CRS proyectado en metros: reproyectalo antes"
                .into(),
        ));
    }
    let (w, h) = (r.width, r.height);
    let n = w * h;
    if n >= NONE as usize {
        return Err(HsError::InvalidInput("terreno demasiado grande".into()));
    }
    let z = &r.data;
    let mut filled = z.clone();
    let mut parent = vec![NONE; n];
    let mut seen = vec![false; n];
    let mut heap = BinaryHeap::new();
    let mut seq = 0u64;
    // Salidas: borde del DEM y celdas junto a NoData.
    for c in 0..n {
        if z[c].is_nan() {
            seen[c] = true;
            continue;
        }
        let (x, y) = (c % w, c / w);
        if x == 0
            || y == 0
            || x == w - 1
            || y == h - 1
            || neighbors(c, w, h).any(|(k, _)| z[k].is_nan())
        {
            seen[c] = true;
            heap.push(Item {
                z: z[c],
                seq,
                cell: c as u32,
            });
            seq += 1;
        }
    }
    if heap.is_empty() {
        return Err(HsError::InvalidInput("el terreno no tiene datos".into()));
    }
    let mut flood = Vec::with_capacity(n);
    while let Some(Item { z: zc, cell, .. }) = heap.pop() {
        flood.push(cell);
        for (k, _) in neighbors(cell as usize, w, h) {
            if seen[k] {
                continue;
            }
            seen[k] = true;
            parent[k] = cell;
            filled[k] = z[k].max(zc);
            heap.push(Item {
                z: filled[k],
                seq,
                cell: k as u32,
            });
            seq += 1;
        }
    }

    // D8: máxima pendiente descendente; si no hay, el padre del llenado.
    let (dx, dy) = (r.geo.dx.abs(), r.geo.dy.abs());
    let mut receiver = vec![NONE; n];
    for &c in &flood {
        let c = c as usize;
        let mut best = (0.0f64, parent[c]);
        for (k, diag) in neighbors(c, w, h) {
            if filled[k].is_nan() {
                continue;
            }
            let d = if diag {
                dx.hypot(dy)
            } else if k / w == c / w {
                dx
            } else {
                dy
            };
            let s = (filled[c] as f64 - filled[k] as f64) / d;
            if s > best.0 {
                best = (s, k as u32);
            }
        }
        // Celda de borde: hacia afuera se prolonga la pendiente que trae desde
        // la celda opuesta. Si es la mayor, el agua sale; si no, se formaría
        // un falso colector a lo largo del borde del DEM.
        if parent[c] == NONE && outward_slope(&filled, c, w, h, dx, dy) >= best.0 {
            best.1 = NONE;
        }
        receiver[c] = best.1;
    }

    // El receptor siempre precede en el orden de llenado: menor cota llena
    // o, en un plano, su padre.
    let order: Vec<u32> = flood.into_iter().rev().collect();
    let mut accumulation: Vec<u32> = z.iter().map(|v| u32::from(!v.is_nan())).collect();
    for &c in &order {
        let to = receiver[c as usize];
        if to != NONE {
            accumulation[to as usize] += accumulation[c as usize];
        }
    }

    let spread = spread(&filled, &receiver, &order, [w, h], [dx, dy]);
    let cell_area = (r.geo.dx * r.geo.dy).abs();
    let depressions = find_depressions(r, &filled, cell_area);
    Ok(FlowAnalysis {
        width: w,
        height: h,
        cell_area,
        filled,
        receiver,
        accumulation,
        spread,
        order,
        depressions,
    })
}

/// Acumulación D∞ sobre la superficie llena `z`. Donde no hay pendiente, o el
/// agua sale del terreno, vale lo que decidió D8.
fn spread(
    z: &[f32],
    receiver: &[u32],
    order: &[u32],
    [w, h]: [usize; 2],
    [dx, dy]: [f64; 2],
) -> Vec<f32> {
    // Vecino por un lado y, de ahí, a la esquina: las ocho caras de Tarboton.
    const FACETS: [[(i64, i64); 2]; 8] = [
        [(1, 0), (1, -1)],
        [(1, 0), (1, 1)],
        [(0, 1), (1, 1)],
        [(0, 1), (-1, 1)],
        [(-1, 0), (-1, 1)],
        [(-1, 0), (-1, -1)],
        [(0, -1), (-1, -1)],
        [(0, -1), (1, -1)],
    ];
    let mut total: Vec<f64> = z
        .iter()
        .map(|v| if v.is_nan() { 0.0 } else { 1.0 })
        .collect();
    for &c in order {
        let c = c as usize;
        if receiver[c] == NONE {
            continue;
        }
        let at = |(i, j): (i64, i64)| {
            let (x, y) = ((c % w) as i64 + i, (c / w) as i64 + j);
            let k = (x >= 0 && y >= 0 && x < w as i64 && y < h as i64)
                .then(|| y as usize * w + x as usize)?;
            (!z[k].is_nan()).then(|| (k, z[k] as f64))
        };
        let z0 = z[c] as f64;
        // Pendiente, las dos celdas y la parte que va a la de la esquina.
        let mut best = (0.0, [receiver[c] as usize; 2], 0.0);
        for [side, corner] in FACETS {
            let (Some((k1, z1)), Some((k2, z2))) = (at(side), at(corner)) else {
                continue;
            };
            let (d1, d2) = if side.1 == 0 { (dx, dy) } else { (dy, dx) };
            let (s1, s2) = ((z0 - z1) / d1, (z1 - z2) / d2);
            let widest = d2.atan2(d1);
            let angle = s2.atan2(s1);
            let (slope, part) = if angle <= 0.0 {
                (s1, 0.0)
            } else if angle >= widest {
                ((z0 - z2) / d1.hypot(d2), 1.0)
            } else {
                (s1.hypot(s2), angle / widest)
            };
            if slope > best.0 {
                best = (slope, [k1, k2], part);
            }
        }
        let (_, [a, b], part) = best;
        total[a] += total[c] * (1.0 - part);
        total[b] += total[c] * part;
    }
    total.iter().map(|v| *v as f32).collect()
}

fn find_depressions(r: &Raster, filled: &[f32], cell_area: f64) -> Vec<Depression> {
    let (w, h) = (r.width, r.height);
    let deep = |c: usize| filled[c] > r.data[c];
    let mut seen = vec![false; w * h];
    let mut out = Vec::new();
    for start in 0..w * h {
        if seen[start] || !deep(start) {
            continue;
        }
        // Cada depresión tiene una sola cota de desborde: se separan las
        // contiguas con cota distinta.
        let level = filled[start];
        seen[start] = true;
        let mut stack = vec![start];
        let (mut cells, mut vol, mut low) = (0usize, 0.0f64, start);
        while let Some(c) = stack.pop() {
            cells += 1;
            vol += level as f64 - r.data[c] as f64;
            if r.data[c] < r.data[low] {
                low = c;
            }
            for (k, _) in neighbors(c, w, h) {
                if !seen[k] && deep(k) && filled[k] == level {
                    seen[k] = true;
                    stack.push(k);
                }
            }
        }
        out.push(Depression {
            area_m2: cells as f64 * cell_area,
            volume_m3: vol * cell_area,
            max_depth_m: level as f64 - r.data[low] as f64,
            spill_m: level as f64,
            lowest: cell_center(r, low),
        });
    }
    out.sort_by(|a, b| b.volume_m3.total_cmp(&a.volume_m3));
    out
}

fn cell_center(r: &Raster, c: usize) -> [f64; 2] {
    let (x, y) = r
        .geo
        .pixel_center((c % r.width) as f64, (c / r.width) as f64);
    [x, y]
}

/// Cuenca delimitada automáticamente.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Basin {
    /// Celda de salida.
    pub outlet_cell: u32,
    pub outlet: [f64; 2],
    pub area_m2: f64,
}

/// Partición en cuencas.
#[derive(Debug, Clone)]
pub struct Basins {
    /// Índice en `basins` por celda, o [`NONE`].
    pub label: Vec<u32>,
    pub basins: Vec<Basin>,
    /// Área que sale del DEM sin formar un cauce de la magnitud pedida.
    pub unassigned_m2: f64,
}

impl FlowAnalysis {
    /// Celdas que drenan a `outlet` (incluida).
    pub fn upstream(&self, outlet: u32) -> Vec<bool> {
        let mut m = vec![false; self.receiver.len()];
        m[outlet as usize] = true;
        for &c in self.order.iter().rev() {
            let to = self.receiver[c as usize];
            if to != NONE && m[to as usize] {
                m[c as usize] = true;
            }
        }
        m
    }

    /// Divide el terreno en una cuenca por tramo de cauce. Es cauce toda
    /// celda que recibe al menos `min_area_m2`.
    pub fn delineate(&self, r: &Raster, min_area_m2: f64) -> HsResult<Basins> {
        if !(min_area_m2.is_finite() && min_area_m2 > self.cell_area) {
            return Err(HsError::InvalidInput(
                "el área mínima debe ser mayor que una celda".into(),
            ));
        }
        let min = min_area_m2 / self.cell_area;
        let stream = |c: usize| self.accumulation[c] as f64 >= min;
        let n = self.receiver.len();
        let mut inflows = vec![0u8; n];
        for c in 0..n {
            if stream(c) && self.receiver[c] != NONE {
                inflows[self.receiver[c] as usize] += 1;
            }
        }
        let mut label = vec![NONE; n];
        let mut basins: Vec<Basin> = Vec::new();
        let mut count: Vec<u64> = Vec::new();
        let mut unassigned = 0u64;
        for &c in self.order.iter().rev() {
            let c = c as usize;
            let to = self.receiver[c];
            // Fin de tramo: sale del DEM o llega a una confluencia.
            let end = stream(c) && (to == NONE || inflows[to as usize] >= 2);
            label[c] = if end {
                basins.push(Basin {
                    outlet_cell: c as u32,
                    outlet: cell_center(r, c),
                    area_m2: 0.0,
                });
                count.push(0);
                basins.len() as u32 - 1
            } else if to == NONE {
                NONE
            } else {
                label[to as usize]
            };
            match label[c] {
                NONE => unassigned += 1,
                l => count[l as usize] += 1,
            }
        }
        for (b, n) in basins.iter_mut().zip(count) {
            b.area_m2 = n as f64 * self.cell_area;
        }
        Ok(Basins {
            label,
            basins,
            unassigned_m2: unassigned as f64 * self.cell_area,
        })
    }
}

/// Contornos de las celdas que cumplen `inside`, en coordenadas del CRS,
/// de mayor a menor área. Los huecos salen como anillos aparte.
pub fn outline(r: &Raster, inside: impl Fn(usize) -> bool) -> Vec<Vec<[f64; 2]>> {
    let (w, h) = (r.width as i64, r.height as i64);
    let at = |x: i64, y: i64| x >= 0 && y >= 0 && x < w && y < h && inside((y * w + x) as usize);
    cell_rings([0, 0, w - 1, h - 1], at)
        .iter()
        .map(|(_, ring)| to_crs(r, ring))
        .collect()
}

/// Parte de una cuenca como polígono, en coordenadas del CRS.
#[derive(Debug, Clone, PartialEq)]
pub struct Polygon {
    pub exterior: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
}

/// Polígonos de cada cuenca. Una cuenca puede dar varios: D8 conecta en
/// diagonal celdas que sólo se tocan en una esquina.
pub fn basin_polygons(r: &Raster, b: &Basins) -> Vec<Vec<Polygon>> {
    let w = r.width as i64;
    let h = r.height as i64;
    // Ventana de cada cuenca, para no recorrer todo el terreno por cuenca.
    let mut win = vec![[i64::MAX, i64::MAX, i64::MIN, i64::MIN]; b.basins.len()];
    for (c, l) in b.label.iter().enumerate() {
        if *l != NONE {
            let (x, y) = (c as i64 % w, c as i64 / w);
            let e = &mut win[*l as usize];
            *e = [e[0].min(x), e[1].min(y), e[2].max(x), e[3].max(y)];
        }
    }
    win.iter()
        .enumerate()
        .map(|(i, win)| {
            let rings = cell_rings(*win, |x, y| {
                x >= 0 && y >= 0 && x < w && y < h && b.label[(y * w + x) as usize] == i as u32
            });
            let (outer, holes): (Vec<_>, Vec<_>) = rings.into_iter().partition(|(a, _)| *a > 0);
            let mut parts: Vec<Polygon> = outer
                .iter()
                .map(|(_, ring)| Polygon {
                    exterior: to_crs(r, ring),
                    holes: Vec::new(),
                })
                .collect();
            for (_, hole) in &holes {
                // El menor exterior que lo contiene (vienen de mayor a menor).
                let p = cell_left_of(hole[0], hole[1]);
                if let Some(k) = outer.iter().rposition(|(_, o)| contains(o, p)) {
                    parts[k].holes.push(to_crs(r, hole));
                }
            }
            parts
        })
        .collect()
}

/// Anillo en esquinas de celda (columna, fila).
type CellRing = Vec<(i64, i64)>;

/// Centro de la celda a la izquierda del comienzo de la arista `a → b`.
fn cell_left_of(a: (i64, i64), b: (i64, i64)) -> (f64, f64) {
    let (dx, dy) = ((b.0 - a.0).signum() as f64, (b.1 - a.1).signum() as f64);
    (
        a.0 as f64 + 0.5 * dx + 0.5 * dy,
        a.1 as f64 + 0.5 * dy - 0.5 * dx,
    )
}

fn contains(ring: &CellRing, p: (f64, f64)) -> bool {
    // Sólo cruzan el rayo horizontal las aristas verticales.
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a.1 as f64 > p.1) != (b.1 as f64 > p.1) && a.0 as f64 > p.0 {
            inside = !inside;
        }
    }
    inside
}

fn to_crs(r: &Raster, ring: &CellRing) -> Vec<[f64; 2]> {
    ring.iter()
        .map(|(x, y)| {
            let (a, b) = r.geo.pixel_center(*x as f64 - 0.5, *y as f64 - 0.5);
            [a, b]
        })
        .collect()
}

/// Anillos de las celdas de `win` (inclusive) que cumplen `inside`, con el
/// doble de su área con signo: positiva los exteriores, negativa los huecos.
/// De mayor a menor área absoluta.
fn cell_rings(win: [i64; 4], inside: impl Fn(i64, i64) -> bool) -> Vec<(i64, CellRing)> {
    // Aristas dirigidas con el interior a la derecha (y hacia abajo).
    let mut next: HashMap<(i64, i64), Vec<(i64, i64)>> = HashMap::new();
    let mut starts = Vec::new();
    for y in win[1]..=win[3] {
        for x in win[0]..=win[2] {
            if !inside(x, y) {
                continue;
            }
            for (open, a, b) in [
                (!inside(x, y - 1), (x, y), (x + 1, y)),
                (!inside(x + 1, y), (x + 1, y), (x + 1, y + 1)),
                (!inside(x, y + 1), (x + 1, y + 1), (x, y + 1)),
                (!inside(x - 1, y), (x, y + 1), (x, y)),
            ] {
                if open {
                    next.entry(a).or_default().push(b);
                    starts.push(a);
                }
            }
        }
    }
    let mut rings: Vec<(i64, CellRing)> = Vec::new();
    for s in starts {
        let Some(first) = next.get_mut(&s).and_then(Vec::pop) else {
            continue;
        };
        let mut ring = vec![s];
        let (mut prev, mut cur) = (s, first);
        while cur != s {
            let d = (cur.0 - prev.0, cur.1 - prev.1);
            // Los vértices colineales no se guardan.
            let Some(opts) = next.get_mut(&cur).filter(|o| !o.is_empty()) else {
                break;
            };
            // En un contacto de esquina se gira hacia el interior, así cada
            // anillo queda simple.
            let k = opts
                .iter()
                .position(|o| (o.0 - cur.0, o.1 - cur.1) == (-d.1, d.0))
                .unwrap_or(0);
            let to = opts.swap_remove(k);
            if (to.0 - cur.0, to.1 - cur.1) != d {
                ring.push(cur);
            }
            prev = cur;
            cur = to;
        }
        let a: i64 = (0..ring.len())
            .map(|i| {
                let (p, q) = (ring[i], ring[(i + 1) % ring.len()]);
                p.0 * q.1 - q.0 * p.1
            })
            .sum();
        rings.push((a, ring));
    }
    rings.sort_by_key(|r| std::cmp::Reverse(r.0.abs()));
    rings
}
