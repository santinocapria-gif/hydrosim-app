//! `hs-surface`: solver 2D de aguas someras completas en CPU f64 (ADR-004).
//!
//! Volúmenes finitos tipo Godunov en malla cartesiana:
//! - flujo HLLC (Toro, 2009) con estimación de ondas de dos rarefacciones;
//! - reconstrucción hidrostática por subceldas de Chen y Noelle (2017, *SIAM
//!   J. Numer. Anal.* 55), que conserva el lago en reposo y no frena láminas
//!   delgadas sobre escalones, como sí hace la de Audusse et al. (2004);
//! - segundo orden MUSCL con minmod sobre cota de agua, tirante y velocidad
//!   (Audusse y Bristeau, 2005) y Heun en el tiempo; primer orden opcional;
//! - fricción de Manning implícita dentro de cada etapa;
//! - limitador de vaciado (Bollermann et al., 2011): ninguna celda entrega más
//!   agua de la que tiene.
//!
//! Opcional: ecuación inercial local, aproximada (`inertial`).

pub mod accel;
mod accelerated;
mod blocks;
mod flux;
mod inertial;
mod solver;

pub use hs_model::surface::{BoundaryCondition as Boundary, Equations, RatingCurve, TimeSeries};
pub use solver::{Diagnostics, Extremes, FROUDE_DEPTH, G, Order, Params, Solver, SurfaceMaterial};
