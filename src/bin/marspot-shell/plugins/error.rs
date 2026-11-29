//! What a plugin hook fails with.

use std::fmt;

#[derive(Debug)]
pub enum PluginError {
    Other(String),
    IoError(std::io::Error),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::Other(s) => write!(f, "{}", s),
            PluginError::IoError(e) => write!(f, "io: {}", e),
        }
    }
}

impl From<std::io::Error> for PluginError {
    fn from(e: std::io::Error) -> Self {
        PluginError::IoError(e)
    }
}
