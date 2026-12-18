//! Chyby konfigurace a tajného úložiště.

use thiserror::Error;

/// Errors returned by configuration persistence and secure secret storage.
#[derive(Debug, Error)]
pub enum SettingsError {
    /// The configuration file could not be read (permissions, I/O failure, ...).
    #[error("konfiguraci {path} se nepodařilo přečíst: {source}")]
    Read {
        /// Path that could not be read.
        path: String,
        #[source]
        source: std::io::Error,
    },

    /// The configuration file (or its parent directory) could not be written.
    #[error("konfiguraci {path} se nepodařilo zapsat: {source}")]
    Write {
        /// Path that could not be written.
        path: String,
        #[source]
        source: std::io::Error,
    },

    /// The configuration file is not valid JSON or does not match the schema.
    #[error("konfigurace {path} není platný JSON: {source}")]
    Parse {
        /// Path of the malformed configuration file.
        path: String,
        #[source]
        source: serde_json::Error,
    },

    /// Serializing the configuration to JSON failed.
    #[error("konfiguraci se nepodařilo serializovat do JSON: {source}")]
    Serialize {
        #[source]
        source: serde_json::Error,
    },

    /// A secure secret store operation failed.
    #[error("tajné úložiště: {0}")]
    Secret(String),
}
