#![doc = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", env!("CARGO_PKG_README")))]

#[cfg(not(windows))]
compile_error!("SharedYAML currently supports Windows only.");

#[cfg(windows)]
mod document;
#[cfg(windows)]
mod transaction;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_notify;

#[cfg(windows)]
pub use document::{Reader, TextTransaction, open};
#[cfg(windows)]
pub use transaction::Transaction;
#[cfg(windows)]
pub use watch::{Change, Subscription};
#[cfg(windows)]
pub use windows_notify::StopEvent as Cancellation;
pub use yaml_serde::Value;

/// Errors from document operations. A failed transaction publishes no
/// changes through SharedYAML. External writers can still change the file.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Yaml(yaml_serde::Error),
    InvalidPath(&'static str),
    ExpectedMapping,
    RemoveRoot,
    NestedTransaction,
    Conflict,
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Yaml(error) => error.fmt(formatter),
            Self::InvalidPath(message) => formatter.write_str(message),
            Self::ExpectedMapping => {
                formatter.write_str("The YAML path passes through a non-mapping value")
            }
            Self::RemoveRoot => {
                formatter.write_str("The document root cannot be removed; replace it with a value")
            }
            Self::NestedTransaction => {
                formatter.write_str("Use the active transaction to access its snapshot")
            }
            Self::Conflict => formatter.write_str("The YAML file changed during the transaction"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Yaml(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<yaml_serde::Error> for Error {
    fn from(error: yaml_serde::Error) -> Self {
        Self::Yaml(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
