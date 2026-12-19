//! Streaming HLS + fMP4 + FairPlay CBCS decryption and ALAC/AAC PCM decoding.

pub mod cbcs;
pub mod decoder;
pub mod fmp4;
pub mod hls;

pub use cbcs::SampleDecryptor;
pub use decoder::{FairPlaySource, StreamSpec};

use std::fmt;

#[derive(Debug)]
pub enum Error {
    Http(String),
    Status(u16),
    Io(std::io::Error),
    Playlist(String),
    Mp4(String),
    Decrypt(String),
    StaleKey,
    Decode(String),
    Unavailable(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(msg) => write!(f, "network: {msg}"),
            Self::Status(code) => write!(f, "HTTP {code}"),
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Playlist(msg) => write!(f, "playlist: {msg}"),
            Self::Mp4(msg) => write!(f, "mp4: {msg}"),
            Self::Decrypt(msg) => write!(f, "decrypt: {msg}"),
            Self::StaleKey => write!(f, "FairPlay key context is stale"),
            Self::Decode(msg) => write!(f, "decode: {msg}"),
            Self::Unavailable(msg) => write!(f, "not available: {msg}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
