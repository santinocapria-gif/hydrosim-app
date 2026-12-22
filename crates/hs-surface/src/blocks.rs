//! El mismo esquema sobre bloques de celdas de distinto tamaño.
//!
//! Cambia sólo cómo se encuentran las celdas vecinas. Entre una celda grande y
//! dos chicas hay dos caras, y lo que sale de una entra en la otra: el volumen
//! se conserva igual que en la malla uniforme. Con todos los bloques del mismo
//! nivel el resultado es el de la malla uniforme.

use crate::flux::{self, Flux, State};
use crate::solver::{
    Cell, Faces, G, Level, Region, Solver, Span, advance_cell, between, muscl, rows_per_task,
    wetness,
};
use hs_mesh::{BLOCK, Grid, SIDE, Side};
use rayon::prelude::*;

const NONE: u32 = u32::MAX;

/// Una cara, entre la celda `a` (oeste o norte) y la `b`; `NONE`: pared.
#[derive(Debug, Clone, Copy)]
struct Link {
    a: u32,
    b: u32,
    /// Corrimiento de la cara respecto del centro del lado, en celdas de `a` y
    /// de `b`: ±¼ en la celda más grande de las dos, 0 en la otra.
    shift: [f32; 2],
}

impl Link {
    fn other(&self, c: usize) -> Option<usize> {
        let n = if self.a == c as u32 { self.b } else { self.a };
        (n != NONE).then_some(n as usize)
    }
}

/// Qué celdas se tocan.
#[derive(Debug)]
pub(crate) struct Links {
    x: Vec<Link>,
    y: Vec<Link>,
    /// Por celda y lado, sus caras en `x` (oeste y este) o `y` (norte y sur).
    /// Si hay dos, cada una es media cara de la celda.
    of: Vec<[[u32; 2]; 4]>,
    /// Bloques que tocan a cada uno.
    around: Vec<Vec<u32>>,
}

impl Links {
    pub fn new(g: &Grid) -> Option<Self> {
        let blocks = g.blocks.as_ref()?;
        let mut l = Self {
            x: Vec::with_capacity(g.len() + g.len() / 8),
            y: Vec::with_capacity(g.len() + g.len() / 8),
            of: vec![[[NONE; 2]; 4]; g.len()],
            around: blocks.around(),
        };
        for c in (0..g.len()).filter(|c| g.active[*c]) {
            for side in Side::ALL {
                let near = g.beside(c, side);
                let forward = matches!(side, Side::East | Side::South);
                match near {
                    [None, _] => {
                        let (a, b) = if forward {
                            (c as u32, NONE)
                        } else {
                            (NONE, c as u32)
                        };
                        l.join(side, a, b, [0.0; 2]);
                    }
                    // La agrega la celda del otro lado.
                    _ if !forward => {}
                    [Some(n), None] => {
                        let mut shift = 0.0;
                        if g.size(n) > g.size(c) {
                            let (p, q) = (g.center(c), g.center(n));
                            // La fila crece hacia el sur; la columna, al este.
                            let ahead = match side {
                                Side::East => p[1] < q[1],
                                _ => p[0] > q[0],
                            };
                            shift = if ahead { 0.25 } else { -0.25 };
                        }
                        l.join(side, c as u32, n as u32, [0.0, shift]);
                    }
                    [Some(m), Some(n)] => {
                        l.join(side, c as u32, m as u32, [-0.25, 0.0]);
                        l.join(side, c as u32, n as u32, [0.25, 0.0]);
                    }
                }
            }
        }
        Some(l)
    }

    /// Agrega la cara que `a` tiene en `side` (o `b` en el opuesto).
    fn join(&mut self, side: Side, a: u32, b: u32, shift: [f32; 2]) {
        let list = match side {
            Side::West | Side::East => &mut self.x,
            Side::North | Side::South => &mut self.y,
        };
        let k = list.len() as u32;
        list.push(Link { a, b, shift });
        let (first, second) = match side {
            Side::West | Side::East => (Side::East, Side::West),
            Side::North | Side::South => (Side::South, Side::North),
        };
        for (c, side) in [(a, first), (b, second)] {
            if c != NONE {
                let slots = &mut self.of[c as usize][side as usize];
                slots[usize::from(slots[0] != NONE)] = k;
            }
        }
    }

    /// Cantidad de caras por eje.
    pub fn count(&self) -> (usize, usize) {
        (self.x.len(), self.y.len())
    }

    /// Cara de borde de una celda.
    pub fn edge(&self, c: usize, side: Side) -> usize {
        self.of[c][side as usize][0] as usize
    }

    fn list(&self, side: Side) -> &[Link] {
        match side {
            Side::West | Side::East => &self.x,
            Side::North | Side::South => &self.y,
        }
    }

    /// Lo que valdría una celda vecina igual a `c` puesta de ese lado. Entre
    /// tamaños distintos sale de la recta que une a la celda grande con el
    /// promedio de las dos chicas, que están a la misma altura que su centro.
    fn beside(&self, level: &[Level], c: usize, side: Side, h_dry: f64) -> Option<Level> {
        let list = self.list(side);
        let other = |cell: usize, face: u32| list.get(face as usize)?.other(cell);
        let me = &level[c];
        let [p, q] = self.of[c][side as usize];
        let n = other(c, p)?;
        if let Some(m) = other(c, q) {
            // Dos más chicas: centros a ½ + ¼ de celda.
            let (a, b) = (&level[n], &level[m]);
            return Some(std::array::from_fn(|k| {
                me[k] + (0.5 * (a[k] + b[k]) - me[k]) / 0.75
            }));
        }
        let [r, t] = self.of[n][side.opposite() as usize];
        if t == NONE {
            return Some(level[n]);
        }
        // Una más grande: centros a ½ + 1 celda. La compañera que está seca no
        // muestra la superficie de esta agua: con ella en el promedio, un lago
        // quieto junto a una orilla tendría pendiente.
        let pair = &level[other(
            n,
            if self.of[c][side as usize][0] == r {
                t
            } else {
                r
            },
        )?];
        let weight = 0.5 * wetness(pair, me, h_dry);
        Some(std::array::from_fn(|k| {
            me[k] + (level[n][k] - (me[k] + weight * (pair[k] - me[k]))) / 1.5
        }))
    }
}

/// Vuelto: la segunda velocidad es la tangencial a la cara.
fn turned([h, w, a, b]: Level) -> Level {
    [h, w, b, a]
}

/// Estado en una cara corrida `t` celdas del centro del lado, y el empuje del
/// fondo entre los dos puntos. `across` son los valores en el otro eje.
fn shifted(s: State, across: &Faces, t: f32) -> (State, f64) {
    if t == 0.0 {
        return (s, 0.0);
    }
    let t = f64::from(t);
    let (lo, hi) = (&across.lo, &across.hi);
    let to = State {
        h: s.h + t * (hi.h - lo.h),
        z: s.z + t * (hi.z - lo.z),
        u: s.u + t * (hi.v - lo.v),
        v: s.v + t * (hi.u - lo.u),
    };
    (to, 0.5 * G * (to.h + s.h) * (to.z - s.z))
}

/// Media de un lado de la celda: una cara entera o dos mitades.
fn side(f: &[Flux], [p, q]: [u32; 2]) -> Flux {
    let a = f[p as usize];
    if q == NONE {
        return a;
    }
    let b = f[q as usize];
    Flux {
        mass: 0.5 * (a.mass + b.mass),
        normal_left: 0.5 * (a.normal_left + b.normal_left),
        normal_right: 0.5 * (a.normal_right + b.normal_right),
        tangential: 0.5 * (a.tangential + b.tangential),
    }
}

/// Caras por tarea.
const CHUNK: usize = 1024;

impl Region {
    /// El agua avanza a lo sumo dos celdas por paso, menos que un bloque:
    /// alcanza con los que tocan a los mojados.
    pub fn update_blocks(&mut self, l: &Links) {
        for b in 0..self.wet.len() {
            let on = |k: usize| self.wet[k] != Span::EMPTY;
            let s = if on(b) || l.around[b].iter().any(|k| on(*k as usize)) {
                Span { lo: 0, hi: BLOCK }
            } else {
                Span::EMPTY
            };
            self.faces[b] = s.join(self.cells[b]);
            self.cells[b] = s;
        }
        self.everywhere = false;
    }
}

impl Solver {
    pub(crate) fn reconstruct_blocks(&mut self, l: &Links) {
        let h_dry = self.p.h_dry;
        let (g, level) = (&self.g, &self.level);
        let second = self.second_order();
        self.rx
            .par_chunks_mut(BLOCK)
            .zip(self.ry.par_chunks_mut(BLOCK))
            .zip(&self.region.cells)
            .enumerate()
            .with_min_len(rows_per_task(BLOCK))
            .for_each(|(b, ((rx, ry), s))| {
                for k in s.cells() {
                    let c = b * BLOCK + k;
                    if !g.active[c] {
                        continue;
                    }
                    let me = level[c];
                    if !second || me[0] < h_dry {
                        rx[k] = Faces::flat(&me, g.z[c]);
                        ry[k] = Faces::flat(&turned(me), g.z[c]);
                        continue;
                    }
                    // Dentro del bloque la vecina está al lado en la memoria.
                    let near = |inside: bool, n: usize, side: Side| {
                        if inside {
                            g.active[n].then(|| level[n])
                        } else {
                            l.beside(level, c, side, h_dry)
                        }
                    };
                    let (i, j) = (k % SIDE, k / SIDE);
                    let west = near(i > 0, c.wrapping_sub(1), Side::West);
                    let east = near(i + 1 < SIDE, c + 1, Side::East);
                    rx[k] = muscl(&me, west, east, h_dry);
                    let north = near(j > 0, c.wrapping_sub(SIDE), Side::North);
                    let south = near(j + 1 < SIDE, c + SIDE, Side::South);
                    ry[k] = muscl(&turned(me), north.map(turned), south.map(turned), h_dry);
                }
            });
    }

    pub(crate) fn fluxes_blocks(&mut self, l: &Links) {
        let (u, h_dry, spans) = (&self.u, self.p.h_dry, &self.region.faces);
        let on = |c: u32| c != NONE && spans[c as usize / BLOCK] != Span::EMPTY;
        let (rx, ry) = (&self.rx, &self.ry);
        for (fluxes, links, along, across) in
            [(&mut self.fx, &l.x, rx, ry), (&mut self.fy, &l.y, ry, rx)]
        {
            fluxes
                .par_chunks_mut(CHUNK)
                .zip(links.par_chunks(CHUNK))
                .for_each(|(fluxes, links)| {
                    for (f, k) in fluxes.iter_mut().zip(links) {
                        if !(on(k.a) || on(k.b)) {
                            continue;
                        }
                        let (a, b) = (k.a as usize, k.b as usize);
                        *f = if k.b == NONE {
                            flux::wall_after(along[a].hi)
                        } else if k.a == NONE {
                            flux::wall_before(along[b].lo)
                        } else {
                            let (left, pa) = shifted(along[a].hi, &across[a], k.shift[0]);
                            let (right, pb) = shifted(along[b].lo, &across[b], k.shift[1]);
                            let mut f = between(u, h_dry, a, b, left, right);
                            f.normal_left += pa;
                            f.normal_right += pb;
                            f
                        };
                    }
                });
        }
    }

    pub(crate) fn limit_outflow_blocks(&mut self, l: &Links, dt: f64) {
        let (g, fx, fy, u) = (&self.g, &self.fx, &self.fy, &self.u);
        let drained: u64 = self
            .supply
            .par_chunks_mut(BLOCK)
            .zip(&self.region.cells)
            .enumerate()
            .with_min_len(rows_per_task(BLOCK))
            .map(|(b, (row, s))| {
                let k = dt / (g.dx * g.row_size(b));
                let mut n = 0;
                for i in s.cells() {
                    let c = b * BLOCK + i;
                    row[i] = 1.0;
                    if !g.active[c] {
                        continue;
                    }
                    // Lo que sale por cada mitad cuenta aunque por la otra entre.
                    let out = |f: &[Flux], s: Side, sign: f64| {
                        let [p, q] = l.of[c][s as usize];
                        let a = (sign * f[p as usize].mass).max(0.0);
                        if q == NONE {
                            a
                        } else {
                            0.5 * (a + (sign * f[q as usize].mass).max(0.0))
                        }
                    };
                    let out = k
                        * (out(fx, Side::East, 1.0)
                            + out(fx, Side::West, -1.0)
                            + out(fy, Side::South, 1.0)
                            + out(fy, Side::North, -1.0));
                    if out > u[c].h {
                        n += 1;
                        row[i] = u[c].h / out;
                    }
                }
                n
            })
            .sum();
        if drained == 0 {
            return;
        }
        self.diag.drained += drained;
        let supply = &self.supply;
        let spans = &self.region.cells;
        for (fluxes, links) in [(&mut self.fx, &l.x), (&mut self.fy, &l.y)] {
            fluxes
                .par_chunks_mut(CHUNK)
                .zip(links.par_chunks(CHUNK))
                .for_each(|(fluxes, links)| {
                    for (f, k) in fluxes.iter_mut().zip(links) {
                        let donor = if f.mass > 0.0 { k.a } else { k.b };
                        // Sin donante es una entrada por el borde. Fuera de la
                        // región no hay flujo ni factor al día.
                        if donor != NONE && spans[donor as usize / BLOCK] != Span::EMPTY {
                            let s = supply[donor as usize];
                            f.mass *= s;
                            f.tangential *= s;
                        }
                    }
                });
        }
    }

    pub(crate) fn update_blocks(&mut self, l: &Links, dt: f64, weight: f64) {
        let (g, h_dry) = (&self.g, self.p.h_dry);
        let (fx, fy, rx, ry) = (&self.fx, &self.fy, &self.rx, &self.ry);
        let clipped: Vec<f64> = self
            .u
            .par_chunks_mut(BLOCK)
            .zip(&self.region.cells)
            .enumerate()
            .with_min_len(rows_per_task(BLOCK))
            .map(|(b, (row, s))| {
                let size = g.row_size(b);
                let k = dt / (g.dx * size);
                let mut clipped = 0.0;
                for i in s.cells() {
                    let c = b * BLOCK + i;
                    if !g.active[c] {
                        continue;
                    }
                    let of = &l.of[c];
                    let (w, e) = (side(fx, of[0]), side(fx, of[1]));
                    let (n, s) = (side(fy, of[2]), side(fy, of[3]));
                    let next: Cell;
                    let lost;
                    (next, lost) = advance_cell(
                        &row[i],
                        [&w, &e, &n, &s],
                        (&rx[c], &ry[c]),
                        (k, dt, h_dry, g.manning[c]),
                    );
                    row[i] = next;
                    clipped += lost;
                }
                clipped * size * size
            })
            .collect();
        self.diag.clipped_m3 += clipped.iter().sum::<f64>() * g.fine_area() * weight;
    }
}
