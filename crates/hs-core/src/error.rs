use thiserror::Error;

/// Error común de HYDROSIM. Cada crate puede definir errores propios y
/// convertirlos a este tipo en sus fronteras públicas.
#[derive(Debug, Error)]
pub enum HsError {
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("dato inválido: {0}")]
    InvalidInput(String),
    #[error("archivo de proyecto corrupto o incompatible: {0}")]
    CorruptProject(String),
    #[error("versión de esquema {found} no soportada (máxima soportada: {supported})")]
    UnsupportedSchema { found: i64, supported: i64 },
    #[error("motor externo: {0}")]
    Engine(String),
}

pub type HsResult<T> = Result<T, HsError>;
