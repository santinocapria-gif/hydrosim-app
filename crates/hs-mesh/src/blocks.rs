//! Bloques anidados: celdas más grandes donde el detalle no hace falta.
//!
//! La malla se parte en bloques de [`SIDE`]×[`SIDE`] celdas iguales. Los de
//! nivel `n` tienen celdas 2ⁿ veces más grandes que las finas, y dos bloques
//! que se tocan difieren a lo sumo en un nivel. Alrededor de lo que no se puede
//! promediar (contorno, obstáculos) siempre hay bloques finos, así que una
//! celda grande nunca toca una pared.

use crate::{BoundaryFace, Grid, Side};

/// Celdas por lado de un bloque.
pub const SIDE: usize = 4;
/// Celdas de un bloque.
pub const BLOCK: usize = SIDE * SIDE;
/// Nivel más grueso: celdas 8 veces más grandes.
pub const MAX_LEVEL: u8 = 3;

const NONE: u32 = u32::MAX;

/// Dónde está cada bloque. La celda `c` es la `c % BLOCK` del bloque
/// `c / BLOCK`, contadas por filas desde el noroeste.
#[derive(Debug, Clone, PartialEq)]
pub struct Blocks {
    /// Columna y fila de su primera celda fina.
    corner: Vec<[u32; 2]>,
    level: Vec<u8>,
    /// Bloque que cubre cada cuadro de `SIDE` celdas finas de lado.
    cover: Vec<u32>,
    /// Cuadros por fila.
    across: usize,
}

impl Blocks {
    /// Cantidad de bloques.
    pub fn count(&self) -> usize {
        self.level.len()
    }

    pub fn level(&self, block: usize) -> u8 {
        self.level[block]
    }

    /// Columna y fila de la primera celda fina que cubre la celda, y cuántas
    /// por lado.
    pub(crate) fn place(&self, c: usize) -> (usize, usize, usize) {
        let (b, k) = (c / BLOCK, c % BLOCK);
        let [x, y] = self.corner[b].map(|v| v as usize);
        let size = 1usize << self.level[b];
        (x + (k % SIDE) * size, y + (k / SIDE) * size, size)
    }

    /// Celda que cubre la posición de la malla fina, que debe existir.
    pub(crate) fn at(&self, x: usize, y: usize) -> Option<usize> {
        let b = self.cover[(y / SIDE) * self.across + x / SIDE];
        (b != NONE).then(|| {
            let b = b as usize;
            let [cx, cy] = self.corner[b].map(|v| v as usize);
            let l = self.level[b];
            b * BLOCK + ((y - cy) >> l) * SIDE + ((x - cx) >> l)
        })
    }

    /// Bloques que tocan a cada uno, también en diagonal.
    pub fn around(&self) -> Vec<Vec<u32>> {
        let (across, down) = (self.across as i64, (self.cover.len() / self.across) as i64);
        (0..self.count())
            .map(|b| {
                let [x, y] = self.corner[b].map(|v| (v as usize / SIDE) as i64);
                let size = 1i64 << self.level[b];
                let mut near = Vec::new();
                for j in y - 1..=y + size {
                    for i in x - 1..=x + size {
                        let ring = i < x || j < y || i == x + size || j == y + size;
                        if !ring || i < 0 || j < 0 || i >= across || j >= down {
                            continue;
                        }
                        let k = self.cover[(j * across + i) as usize];
                        if k != NONE && !near.contains(&k) {
                            near.push(k);
                        }
                    }
                }
                near
            })
            .collect()
    }

    pub(crate) fn valid(&self, nx: usize, ny: usize, cells: usize) -> bool {
        self.across == nx.div_ceil(SIDE)
            && self.cover.len() == self.across * ny.div_ceil(SIDE)
            && self.corner.len() == self.level.len()
            && cells == self.level.len() * BLOCK
    }
}

/// Cuadros de `SIDE` celdas finas de lado y el nivel de cada uno.
struct Plan {
    across: usize,
    down: usize,
    level: Vec<u8>,
}

impl Plan {
    /// Cuadros que cubre el bloque de nivel `l` que contiene al cuadro.
    fn members(&self, x: usize, y: usize, l: u8) -> impl Iterator<Item = usize> + use<> {
        let size = 1usize << l;
        let (x, y, across) = (x & !(size - 1), y & !(size - 1), self.across);
        (y..y + size).flat_map(move |j| (x..x + size).map(move |i| j * across + i))
    }

    fn fits(&self, x: usize, y: usize, l: u8) -> bool {
        let size = 1usize << l;
        (x | (size - 1)) < self.across && (y | (size - 1)) < self.down
    }

    /// Parte los bloques que tocan a otros más de un nivel más finos.
    fn grade(&mut self) {
        loop {
            let mut split = Vec::new();
            for y in 0..self.down {
                for x in 0..self.across {
                    let l = self.level[y * self.across + x];
                    let size = 1usize << l;
                    if l < 2 || x % size != 0 || y % size != 0 {
                        continue;
                    }
                    let near = (y.saturating_sub(1)..(y + size + 1).min(self.down)).any(|j| {
                        (x.saturating_sub(1)..(x + size + 1).min(self.across))
                            .any(|i| self.level[j * self.across + i] + 1 < l)
                    });
                    if near {
                        split.push((x, y, l));
                    }
                }
            }
            if split.is_empty() {
                return;
            }
            for (x, y, l) in split {
                for k in self.members(x, y, l) {
                    self.level[k] = l - 1;
                }
            }
        }
    }
}

impl Grid {
    /// Junta celdas de una malla uniforme en otras 2, 4 u 8 veces más grandes
    /// (`levels` 1, 2 o 3) donde:
    /// - no está marcado en `detail`, por celda;
    /// - todas son activas, y las que las rodean también;
    /// - tienen el mismo material;
    /// - el terreno, en la celda grande y lo que la rodea, no se aparta de un
    ///   plano ni tiene escalones de más de `relief` m: un cordón o una zanja
    ///   siguen a la resolución fina.
    ///
    /// Los bloques sin ninguna celda activa no se guardan.
    pub fn coarsen(&self, levels: u8, relief: f64, detail: &[bool]) -> Grid {
        assert!(self.blocks.is_none() && detail.len() == self.len() && levels <= MAX_LEVEL);
        let (nx, ny) = (self.nx, self.ny);
        let (across, down) = (nx.div_ceil(SIDE), ny.div_ceil(SIDE));
        let n = across * down;
        // Celdas finas de un cuadro, dentro de la malla.
        let cells = |k: usize| {
            let (x, y) = (k % across * SIDE, k / across * SIDE);
            (y..(y + SIDE).min(ny)).flat_map(move |j| (x..(x + SIDE).min(nx)).map(move |i| (i, j)))
        };
        let full: Vec<bool> = (0..n)
            .map(|k| {
                let mut count = 0;
                cells(k).all(|(i, j)| {
                    count += 1;
                    self.active[j * nx + i]
                }) && count == BLOCK
            })
            .collect();
        let free: Vec<bool> = (0..n)
            .map(|k| {
                let (x, y) = (k % across, k / across);
                let border = x == 0 || y == 0 || x + 1 == across || y + 1 == down;
                !border
                    && (y - 1..=y + 1).all(|j| (x - 1..=x + 1).all(|i| full[j * across + i]))
                    && !cells(k).any(|(i, j)| detail[j * nx + i])
            })
            .collect();
        let mut plan = Plan {
            across,
            down,
            level: vec![0; n],
        };
        for l in (1..=levels).rev() {
            let size = 1usize << l;
            for y in (0..down).step_by(size) {
                for x in (0..across).step_by(size) {
                    if plan.fits(x, y, l)
                        && plan.members(x, y, l).all(|k| free[k] && plan.level[k] == 0)
                        && self.smooth(x * SIDE, y * SIDE, size, relief)
                    {
                        for k in plan.members(x, y, l) {
                            plan.level[k] = l;
                        }
                    }
                }
            }
        }
        plan.grade();
        self.gather(&plan, levels)
    }

    /// ¿Cada celda de `size` celdas finas de lado del bloque que empieza en
    /// (`x`, `y`) tiene un solo material y un terreno casi plano?
    fn smooth(&self, x: usize, y: usize, size: usize, relief: f64) -> bool {
        (0..BLOCK).all(|k| {
            let (x, y) = (x + k % SIDE * size, y + k / SIDE * size);
            let material = self.material[y * self.nx + x];
            let same = (y..y + size).all(|j| {
                let row = j * self.nx + x;
                self.material[row..row + size]
                    .iter()
                    .all(|m| *m == material)
            });
            // Con el entorno: dentro de una celda de 2×2 un escalón es
            // idéntico a una pendiente.
            same && self.roughness(x - size / 2, y - size / 2, 2 * size) <= relief
        })
    }

    /// Cuánto se aparta de un plano el terreno de un cuadro de `n` celdas de
    /// lado: el mayor desvío de una celda, o del salto entre dos vecinas (m).
    fn roughness(&self, x: usize, y: usize, n: usize) -> f64 {
        let mid = 0.5 * (n - 1) as f64;
        let z = |i: usize, j: usize| self.z[(y + j) * self.nx + x + i];
        let cells = || (0..n * n).map(|k| (k % n, k / n));
        let (mut mean, mut sx, mut sy) = (0.0, 0.0, 0.0);
        for (i, j) in cells() {
            mean += z(i, j);
            sx += z(i, j) * (i as f64 - mid);
            sy += z(i, j) * (j as f64 - mid);
        }
        // Suma de los cuadrados de las distancias al centro, por eje.
        let spread = n as f64 * (0..n).map(|i| (i as f64 - mid).powi(2)).sum::<f64>();
        let (mean, sx, sy) = (mean / (n * n) as f64, sx / spread, sy / spread);
        cells()
            .map(|(i, j)| {
                let plane = mean + sx * (i as f64 - mid) + sy * (j as f64 - mid);
                let mut off = (z(i, j) - plane).abs();
                if i + 1 < n {
                    off = off.max((z(i + 1, j) - z(i, j) - sx).abs());
                }
                if j + 1 < n {
                    off = off.max((z(i, j + 1) - z(i, j) - sy).abs());
                }
                off
            })
            .fold(0.0, f64::max)
    }

    fn gather(&self, plan: &Plan, levels: u8) -> Grid {
        let (nx, ny, across) = (self.nx, self.ny, plan.across);
        // Cerca en el terreno, cerca en la memoria.
        let mut order: Vec<(usize, usize)> = (0..plan.down)
            .flat_map(|y| (0..across).map(move |x| (x, y)))
            .filter(|(x, y)| {
                let size = 1usize << plan.level[y * across + x];
                x % size == 0 && y % size == 0
            })
            .filter(|(x, y)| {
                let (x, y) = (x * SIDE, y * SIDE);
                (y..(y + SIDE).min(ny))
                    .any(|j| (x..(x + SIDE).min(nx)).any(|i| self.active[j * nx + i]))
            })
            .collect();
        order.sort_by_key(|(x, y)| (y >> levels, x >> levels, *y, *x));
        let mut blocks = Blocks {
            corner: Vec::with_capacity(order.len()),
            level: Vec::with_capacity(order.len()),
            cover: vec![NONE; across * plan.down],
            across,
        };
        for (b, (x, y)) in order.iter().enumerate() {
            let level = plan.level[y * across + x];
            blocks.corner.push([(x * SIDE) as u32, (y * SIDE) as u32]);
            blocks.level.push(level);
            for k in plan.members(*x, *y, level) {
                blocks.cover[k] = b as u32;
            }
        }
        let n = order.len() * BLOCK;
        let mut g = Grid {
            nx,
            ny,
            dx: self.dx,
            origin: self.origin,
            z: vec![0.0; n],
            active: vec![false; n],
            manning: vec![0.0; n],
            material: vec![0; n],
            rain_factor: vec![1.0; n],
            faces: Vec::with_capacity(self.faces.len()),
            blocks: None,
        };
        for c in 0..n {
            let (x, y, size) = blocks.place(c);
            if x >= nx || y >= ny || !self.active[y * nx + x] {
                continue;
            }
            let k = y * nx + x;
            g.active[c] = true;
            g.manning[c] = self.manning[k];
            g.material[c] = self.material[k];
            let mean = |v: &[f64]| {
                let sum: f64 = (y..y + size)
                    .flat_map(|j| &v[j * nx + x..j * nx + x + size])
                    .sum();
                sum / (size * size) as f64
            };
            g.z[c] = mean(&self.z);
            g.rain_factor[c] = mean(&self.rain_factor);
        }
        g.faces.extend(self.faces.iter().map(|f| {
            let k = f.cell as usize;
            BoundaryFace {
                cell: blocks.at(k % nx, k / nx).expect("celda activa") as u32,
                ..*f
            }
        }));
        g.blocks = Some(blocks);
        g
    }

    /// Celdas activas que tocan un lado de `c`: ninguna, una, o dos más chicas
    /// (la del norte o la del oeste primero).
    pub fn beside(&self, c: usize, side: Side) -> [Option<usize>; 2] {
        let (x, y, size) = self.place(c);
        let (x, y, size) = (x as i64, y as i64, size as i64);
        let (first, half) = match side {
            Side::West => ([x - 1, y], [0, size / 2]),
            Side::East => ([x + size, y], [0, size / 2]),
            Side::North => ([x, y - 1], [size / 2, 0]),
            Side::South => ([x, y + size], [size / 2, 0]),
        };
        let at = |x, y| self.cell_at(x, y).filter(|k| self.active[*k]);
        let a = at(first[0], first[1]);
        let b = at(first[0] + half[0], first[1] + half[1]).filter(|b| Some(*b) != a);
        if a.is_some() { [a, b] } else { [b, None] }
    }
}
