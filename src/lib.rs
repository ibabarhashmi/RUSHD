//! Rushd: a personal agent kernel with permanent memory.
//!
//! The loop belongs to Rushd; the model is a pure function behind a `brain`
//! adapter. Storage is one SQLite file. Every external effect is a row.

#[cfg(not(unix))]
compile_error!("Rushd currently supports Unix platforms only (macOS and Linux).");

pub mod aar;
pub mod brain;
pub mod cli;
pub mod config;
pub mod doctor;
pub mod effects;
pub mod egress;
pub mod evals;
pub mod handoff;
pub mod kernel;
pub mod loops;
pub mod memory;
pub mod prompts;
pub mod server;
pub mod sources;
pub mod store;
pub mod tools;
pub mod util;

use std::fmt;

#[derive(Debug)]
pub enum Error {
    Msg(String),
    Io(std::io::Error),
    Db(rusqlite::Error),
    Json(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Msg(m) => write!(f, "{}", m),
            Error::Io(e) => write!(f, "{}", e),
            Error::Db(e) => write!(f, "store: {}", e),
            Error::Json(e) => write!(f, "json: {}", e),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::Msg(s)
    }
}

impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error::Msg(s.to_string())
    }
}

pub type Res<T> = Result<T, Error>;

/// A user-facing refusal: printed as one line, exit code 1.
pub fn die<T>(msg: impl Into<String>) -> Res<T> {
    Err(Error::Msg(msg.into()))
}
