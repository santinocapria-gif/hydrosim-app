//! `hs-coupling`: superficie 2D y red de drenaje en una sola simulación.
//!
//! - [`Opening`]: caudal por sumideros y tapas;
//! - [`layout`]: a qué celda va cada boca;
//! - [`Coupled`]: avance sincronizado y balance conjunto.
//!
//! Usa el motor SWMM, que admite una sola simulación por proceso.

mod coupled;
mod layout;
mod opening;

pub use coupled::{Balance, Coupled, ElementTotals, Settings, stable_step};
pub use layout::{Connection, Layout, SurfaceOutfall, layout};
pub use opening::{ORIFICE, Opening, WEIR};
