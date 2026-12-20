//! `hs-core`: tipos base compartidos por todos los módulos de HYDROSIM.
//!
//! Este crate no depende de ningún otro crate del workspace (capa más baja).

pub mod error;
pub mod logging;
pub mod mass;

pub use error::{HsError, HsResult};
pub use mass::{MassLedger, MassTerm, NeumaierSum};
