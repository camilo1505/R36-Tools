use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("library folder not found or not a directory: {0}")]
    InvalidRoot(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid data: {0}")]
    InvalidData(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
