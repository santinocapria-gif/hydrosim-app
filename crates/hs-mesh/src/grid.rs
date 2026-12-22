//! Malla de cálculo. Fila 0 al norte; `x` crece al este e `y` al norte.

use crate::blocks::{BLOCK, Blocks};
use hs_core::{HsError, HsResult};

/// Lado de una celda.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    West,
    East,
    North,
    South,
}

impl Side {
    pub const ALL: [Self; 4] = [Self::West, Self::East, Self::North, Self::South];

    pub fn opposite(self) -> Self {
        match self {
            Self::West => Self::East,
            Self::East => Self::West,
            Self::North => Self::South,
            Self::South => Self::North,
        }
    }

    /// Desplazamiento (columna, fila) hacia la celda vecina.
    pub fn offset(self) -> (i64, i64) {
        match self {
            Self::West => (-1, 0),
            Self::East => (1, 0),
            Self::North => (0, -1),
            Self::South => (0, 1),
        }
    }
}

/// Cara del contorno con una condición de borde. Las caras del contorno que
/// no figuran son pared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundaryFace {
    pub cell: u32,
    pub side: Side,
    /// Índice de la condición de borde.
    pub boundary: u16,
}

/// Celdas cuadradas. Los arreglos van por celda: si la malla es uniforme, por
/// filas; si tiene bloques, en el orden de [`Blocks`].
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    /// Columnas de la malla más fina.
    pub nx: usize,
    /// Filas de la malla más fina.
    pub ny: usize,
    /// Tamaño de las celdas más finas (m).
    pub dx: f64,
    /// Esquina noroeste en coordenadas del CRS.
    pub origin: [f64; 2],
    /// Cota de fondo (m).
    pub z: Vec<f64>,
    /// `false`: fuera del dominio u obstáculo.
    pub active: Vec<bool>,
    /// Manning (s/m^⅓).
    pub manning: Vec<f64>,
    /// Índice de material.
    pub material: Vec<u16>,
    /// Área que capta lluvia relativa a la de la celda (>1 si recibe techos).
    pub rain_factor: Vec<f64>,
    pub faces: Vec<BoundaryFace>,
    /// `None`: todas las celdas miden lo mismo.
    pub blocks: Option<Blocks>,
}

impl Grid {
    /// Malla rectangular completa, con cota en función del centro de celda.
    pub fn rectangular(
        nx: usize,
        ny: usize,
        dx: f64,
        manning: f64,
        z: impl Fn(f64, f64) -> f64,
    ) -> Self {
        let n = nx * ny;
        let mut g = Self {
            nx,
            ny,
            dx,
            origin: [0.0, ny as f64 * dx],
            z: vec![0.0; n],
            active: vec![true; n],
            manning: vec![manning; n],
            material: vec![0; n],
            rain_factor: vec![1.0; n],
            faces: Vec::new(),
            blocks: None,
        };
        for c in 0..n {
            let [x, y] = g.center(c);
            g.z[c] = z(x, y);
        }
        g
    }

    /// Cantidad de celdas, activas o no.
    pub fn len(&self) -> usize {
        self.z.len()
    }

    pub fn is_empty(&self) -> bool {
        self.z.is_empty()
    }

    /// Columna y fila de la primera celda fina que cubre `c`, y cuántas por
    /// lado.
    pub(crate) fn place(&self, c: usize) -> (usize, usize, usize) {
        match &self.blocks {
            None => (c % self.nx, c / self.nx, 1),
            Some(b) => b.place(c),
        }
    }

    /// Lado de la celda (m).
    pub fn size(&self, c: usize) -> f64 {
        self.dx * self.place(c).2 as f64
    }

    /// Área de la celda (m²).
    pub fn area(&self, c: usize) -> f64 {
        self.size(c) * self.size(c)
    }

    /// Área de las celdas más finas (m²).
    pub fn fine_area(&self) -> f64 {
        self.dx * self.dx
    }

    /// Celdas seguidas que miden lo mismo: una fila, o un bloque.
    pub fn row(&self) -> usize {
        if self.blocks.is_some() {
            BLOCK
        } else {
            self.nx
        }
    }

    /// Lado de las celdas de la fila `j` de [`Grid::row`], en celdas finas.
    pub fn row_size(&self, j: usize) -> f64 {
        self.blocks
            .as_ref()
            .map_or(1.0, |b| f64::from(1u8 << b.level(j)))
    }

    /// Centro de la celda en coordenadas del CRS.
    pub fn center(&self, c: usize) -> [f64; 2] {
        let (x, y, size) = self.place(c);
        let half = 0.5 * size as f64;
        [
            self.origin[0] + (x as f64 + half) * self.dx,
            self.origin[1] - (y as f64 + half) * self.dx,
        ]
    }

    /// Celda, activa o no, que cubre la columna y fila de la malla más fina.
    pub fn cell_at(&self, x: i64, y: i64) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.nx as i64 || y >= self.ny as i64 {
            return None;
        }
        let (x, y) = (x as usize, y as usize);
        match &self.blocks {
            None => Some(y * self.nx + x),
            Some(b) => b.at(x, y),
        }
    }

    /// Valores por celda como imagen de `nx`×`ny` a la resolución más fina;
    /// NaN donde no hay celda activa.
    pub fn raster(&self, v: impl Fn(usize) -> f32) -> Vec<f32> {
        if self.blocks.is_none() {
            return (0..self.len())
                .map(|c| if self.active[c] { v(c) } else { f32::NAN })
                .collect();
        }
        let mut out = vec![f32::NAN; self.nx * self.ny];
        for c in (0..self.len()).filter(|c| self.active[*c]) {
            let (x, y, size) = self.place(c);
            let value = v(c);
            for j in y..y + size {
                out[j * self.nx + x..j * self.nx + x + size].fill(value);
            }
        }
        out
    }

    /// Celda activa que contiene el punto o, si no la hay, la más cercana a
    /// menos de `reach` celdas (centro a punto).
    pub fn cell_near(&self, p: [f64; 2], reach: f64) -> Option<usize> {
        let x = (p[0] - self.origin[0]) / self.dx;
        let y = (self.origin[1] - p[1]) / self.dx;
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        let r = reach.ceil() as i64 + 1;
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        let inside = |i: i64, j: i64| self.cell_at(i, j).filter(|c| self.active[*c]);
        inside(i, j).or_else(|| {
            (j.saturating_sub(r)..=j.saturating_add(r))
                .flat_map(|b| (i.saturating_sub(r)..=i.saturating_add(r)).map(move |a| (a, b)))
                .filter_map(|(a, b)| {
                    let d = (a as f64 + 0.5 - x).hypot(b as f64 + 0.5 - y);
                    Some((d, inside(a, b)?)).filter(|q| q.0 <= reach)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|q| q.1)
        })
    }

    /// Celda vecina activa en una malla uniforme. Con bloques puede haber dos:
    /// ver [`Grid::beside`].
    pub fn neighbor(&self, c: usize, side: Side) -> Option<usize> {
        self.beside(c, side)[0]
    }

    /// Asigna `boundary` a todas las caras de borde del lado indicado de la
    /// malla rectangular.
    pub fn set_side(&mut self, side: Side, boundary: u16) {
        for c in 0..self.len() {
            let (x, y, size) = self.place(c);
            let on = match side {
                Side::West => x == 0,
                Side::East => x + size == self.nx,
                Side::North => y == 0,
                Side::South => y + size == self.ny,
            };
            if on && self.active[c] {
                self.faces.push(BoundaryFace {
                    cell: c as u32,
                    side,
                    boundary,
                });
            }
        }
    }

    pub fn active_cells(&self) -> usize {
        self.active.iter().filter(|a| **a).count()
    }

    pub fn validate(&self) -> HsResult<()> {
        let bad = |m: &str| Err(HsError::InvalidInput(format!("malla: {m}")));
        let n = self.len();
        if n == 0 || n >= u32::MAX as usize {
            return bad("cantidad de celdas inválida");
        }
        if !(self.dx.is_finite() && self.dx > 0.0) {
            return bad("tamaño de celda inválido");
        }
        if [
            self.z.len(),
            self.active.len(),
            self.manning.len(),
            self.material.len(),
            self.rain_factor.len(),
        ]
        .iter()
        .any(|l| *l != n)
            || match &self.blocks {
                None => n != self.nx * self.ny,
                Some(b) => !b.valid(self.nx, self.ny, n),
            }
        {
            return bad("arreglos de distinto tamaño");
        }
        if self.active_cells() == 0 {
            return bad("no hay celdas activas");
        }
        for c in (0..n).filter(|c| self.active[*c]) {
            if !self.z[c].is_finite() {
                return bad("celda activa sin cota");
            }
            if !(self.manning[c].is_finite() && self.manning[c] >= 0.0) {
                return bad("Manning inválido");
            }
            if !(self.rain_factor[c].is_finite() && self.rain_factor[c] >= 0.0) {
                return bad("factor de lluvia inválido");
            }
        }
        let mut seen = std::collections::HashSet::new();
        for f in &self.faces {
            let c = f.cell as usize;
            if c >= n || !self.active[c] || self.neighbor(c, f.side).is_some() {
                return bad("condición de borde en una cara que no es del contorno");
            }
            if !seen.insert((f.cell, f.side.offset())) {
                return bad("dos condiciones de borde en la misma cara");
            }
        }
        Ok(())
    }
}
