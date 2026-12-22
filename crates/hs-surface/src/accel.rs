//! Lo que el solver le pide a una placa de video.
//!
//! La placa hace los pasos hidráulicos, la lluvia y la infiltración. Los
//! intercambios con la red y el balance siguen acá, en f64. El agua cruza en
//! unidades enteras: el volumen es el mismo de los dos lados.

use crate::{Boundary, Params, SurfaceMaterial};
use hs_core::HsResult;

/// Unidad de tirante del cálculo acelerado (m).
pub const UNIT: f64 = 1.0 / (1u32 << 24) as f64;
/// Tirante que ya no entra con margen en 32 bits (m).
pub const DEEPEST: f64 = 240.0;

/// Una cara de borde.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelEdge {
    pub cell: usize,
    pub boundary: usize,
    /// La cara es normal al eje x.
    pub x_axis: bool,
    /// La normal saliente apunta al este o al sur.
    pub forward: bool,
}

/// Datos que no cambian durante la corrida.
pub struct Setup<'a> {
    pub nx: usize,
    pub ny: usize,
    pub dx: f64,
    /// Cota sobre `datum`; nunca negativa.
    pub bed: &'a [f64],
    pub datum: f64,
    pub active: &'a [bool],
    pub manning: &'a [f64],
    /// Material de cada celda, en `materials`.
    pub material: &'a [u16],
    pub materials: &'a [SurfaceMaterial],
    /// Fracción de la lluvia que recibe cada celda.
    pub rain_factor: &'a [f64],
    pub params: Params,
    pub boundaries: &'a [Boundary],
    /// Agrupadas por condición de borde, en orden.
    pub edges: &'a [AccelEdge],
}

/// Un borde al empezar y al terminar una ventana. Entre los dos, lineal.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Forcing {
    /// Nivel impuesto, o el que reparte el caudal (sobre `datum`, m).
    pub level: [f64; 2],
    /// Caudal impuesto (m³/s).
    pub discharge: [f64; 2],
}

/// Tramo de tiempo sin quiebres en los bordes.
pub struct Window<'a> {
    pub start: f64,
    pub seconds: f64,
    /// Pasado este tiempo no empieza otro paso; con cero, se da uno solo.
    pub pause: f64,
    /// Lluvia e infiltración, si hay.
    pub sources: Option<Sources>,
    /// Mayor lámina impuesta en un borde, al empezar y al terminar (m): la onda
    /// que entra también limita el paso.
    pub edge_depth: [f64; 2],
    pub forcing: &'a [Forcing],
}

/// Lluvia e infiltración durante una ventana.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sources {
    /// Se aplican al terminar el paso en que pasó este tiempo (s).
    pub every: f64,
    /// Segundos y lluvia (m) de antes de la ventana, sin aplicar.
    pub since: f64,
    pub carry: f64,
    /// Intensidad durante la ventana (m/s).
    pub rate: f64,
}

/// Resultado de una ventana.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Advance {
    /// Tiempo avanzado (s), a lo sumo `Window::seconds`.
    pub seconds: f64,
    /// Hasta qué momento de la ventana se aplicaron las fuentes (s), si se
    /// aplicaron.
    pub soaked: Option<f64>,
    pub steps: u64,
    pub dt: f64,
    pub dt_min: f64,
    pub max_froude: f64,
    pub drained: u64,
    /// Unidades agregadas al llevar a cero tirantes negativos.
    pub clipped: u64,
    pub above_curve: f64,
}

/// Estado completo, por celda.
#[derive(Debug, Clone, Default)]
pub struct AccelState {
    pub depth: Vec<u32>,
    /// Caudal por unidad de ancho; el segundo, positivo al sur (m²/s).
    pub discharge: Vec<[f32; 2]>,
    /// Lámina retenida en depresiones, en las mismas unidades.
    pub retained: Vec<u32>,
}

/// Lo que se trae de la placa.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub depth: Vec<u32>,
    pub discharge: Vec<[f32; 2]>,
    pub retained: Vec<u32>,
    /// Unidades llovidas e infiltradas en cada celda desde la última carga.
    pub sources: Vec<[u32; 2]>,
    /// Máximos: tirante, velocidad, su producto, llegada (negativa si nunca) y
    /// Froude.
    pub peaks: Vec<[f32; 5]>,
    /// Unidades que entraron y salieron por cada cara de borde desde la
    /// lectura anterior.
    pub edges: Vec<[u64; 2]>,
}

pub trait Accelerator: Send {
    /// Nombre del dispositivo.
    fn device(&self) -> &str;
    /// Carga un estado y reinicia máximos y volúmenes. La humedad del suelo
    /// sigue como estaba.
    fn load(&mut self, s: &AccelState) -> HsResult<()>;
    /// Celdas cuyo tirante se necesita después de cada paso.
    fn watch(&mut self, cells: &[usize]) -> HsResult<()>;
    /// Tirantes de esas celdas, en el mismo orden, al último avance.
    fn watched(&self) -> &[u32];
    /// Cambia el tirante de una celda antes del próximo avance.
    fn set_depth(&mut self, cell: usize, depth: u32);
    /// Avanza la ventana, o parte de ella si tarda: hay que mirar cuánto.
    fn advance(&mut self, w: &Window) -> HsResult<Advance>;
    /// Aplica `seconds` de infiltración y `rain` metros de lluvia.
    fn sources(&mut self, seconds: f64, rain: f64) -> HsResult<()>;
    fn snapshot(&mut self) -> HsResult<Snapshot>;
}
