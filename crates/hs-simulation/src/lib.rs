//! `hs-simulation`: lleva un modelo 2D del proyecto a una corrida.
//!
//! - [`prepare`] resuelve terreno, geometrías, materiales y bordes en una malla;
//! - [`run`] integra con `hs-surface` (o `hs-coupling` si hay red) y escribe los resultados;
//! - [`protocol`] son los mensajes entre `hydrosim-worker` y la interfaz.
//!
//! Las corridas de la interfaz van siempre en el proceso worker; la interfaz
//! usa de aquí sólo la vista previa de malla, el protocolo y la lectura.

pub mod frames;
pub mod prepare;
pub mod protocol;
pub mod results;
mod run;

pub use frames::{Frames, RunScene, Snapshot, load_job, load_scene};
/// Prueba de la placa de video.
pub use hs_gpu::{Measure, TEST_SIDES, measure};
/// Lectura y escritura de redes en el formato de SWMM.
pub use hs_network::inp;
pub use prepare::{Job, Prepared, PreparedNetwork, Processor, prepare};
pub use results::{Field, NetworkSummary, Run, Summary, list_runs};
pub use run::{Progress, run};
