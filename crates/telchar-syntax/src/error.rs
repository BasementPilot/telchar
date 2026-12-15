//! Error type shared by all Telchar crates.
//!
//! PDF defines no error codes, so every [`ErrorKind`] names the ISO 32000-2
//! clause whose rule was violated ([`ErrorKind::clause`]). Unimplemented
//! features always raise [`ErrorKind::Unsupported`]; they never produce a
//! silently wrong result.

use std::fmt;

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Input ended before a syntactic construct was complete.
    UnexpectedEof,
    /// A token appeared where it is not allowed.
    UnexpectedToken,
    /// A number does not match the grammar of 7.3.3 or does not fit the
    /// implementation's representation (Annex C).
    InvalidNumber,
    /// A literal or hexadecimal string is malformed (7.3.4).
    InvalidString,
    /// A name is malformed or contains a null byte (7.3.5).
    InvalidName,
    /// A dictionary is malformed: non-name key, missing value or duplicate key (7.3.7).
    InvalidDictionary,
    /// A stream is malformed: wrong EOL after `stream`, bad `Length`, missing `endstream` (7.3.8).
    InvalidStream,
    /// An object or generation number violates 7.3.10 (errata #379) or 7.5.4.
    InvalidObjectNumber,
    /// An indirect object definition is malformed (7.3.10).
    InvalidIndirectObject,
    /// The file header is missing or malformed (7.5.2).
    InvalidHeader,
    /// A cross-reference table is malformed (7.5.4).
    InvalidXref,
    /// The trailer, `startxref` or `%%EOF` is malformed (7.5.5).
    InvalidTrailer,
    /// The encryption dictionary or encrypted data is malformed (7.6).
    InvalidEncryption,
    /// The file needs another password, or a password for a new file is not
    /// allowed (7.6.4).
    InvalidPassword,
    /// The document structure violates 7.7 (catalog, page tree, page objects).
    InvalidDocument,
    /// A content stream or operator is malformed (7.8.2, clause 8).
    InvalidContent,
    /// A digital signature or its signature field is malformed, or cannot be
    /// created (12.7.5.5, 12.8).
    InvalidSignature,
    /// A value is outside the range the specification permits.
    OutOfRange,
    /// A configured implementation limit was exceeded (Annex C).
    LimitExceeded,
    /// A real number is not finite and cannot be written (7.3.3).
    NonFiniteReal,
    /// A feature that the specification defines but Telchar does not implement yet.
    /// The payload is the clause that defines the feature.
    Unsupported(&'static str),
    /// An I/O error, reported as text so that `Error` stays `Clone + Eq`.
    Io(String),
}

impl ErrorKind {
    /// The ISO 32000-2 clause that defines the violated rule.
    #[must_use]
    pub fn clause(&self) -> &'static str {
        match self {
            Self::UnexpectedEof | Self::UnexpectedToken => "7.2",
            Self::InvalidNumber | Self::NonFiniteReal => "7.3.3",
            Self::InvalidString => "7.3.4",
            Self::InvalidName => "7.3.5",
            Self::InvalidDictionary => "7.3.7",
            Self::InvalidStream => "7.3.8",
            Self::InvalidObjectNumber | Self::InvalidIndirectObject => "7.3.10",
            Self::InvalidHeader => "7.5.2",
            Self::InvalidXref => "7.5.4",
            Self::InvalidTrailer => "7.5.5",
            Self::InvalidEncryption => "7.6",
            Self::InvalidPassword => "7.6.4",
            Self::InvalidDocument => "7.7",
            Self::InvalidContent => "7.8.2",
            Self::InvalidSignature => "12.8",
            Self::OutOfRange => "-",
            Self::LimitExceeded => "Annex C",
            Self::Unsupported(clause) => clause,
            Self::Io(_) => "-",
        }
    }
}

/// An error with an optional byte offset into the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The kind of error.
    pub kind: ErrorKind,
    /// Byte offset in the input where the problem was detected, if known.
    pub offset: Option<u64>,
    /// Human-readable detail.
    pub message: String,
}

impl Error {
    /// Creates an error without an offset.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, offset: None, message: message.into() }
    }

    /// Creates an error at a byte offset.
    pub fn at(kind: ErrorKind, offset: usize, message: impl Into<String>) -> Self {
        Self { kind, offset: Some(offset as u64), message: message.into() }
    }

    /// Creates an [`ErrorKind::Unsupported`] error for a feature defined in `clause`.
    pub fn unsupported(clause: &'static str, message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unsupported(clause), message)
    }

    /// Returns the error with `offset` set if it had none.
    #[must_use]
    pub fn with_offset(mut self, offset: usize) -> Self {
        if self.offset.is_none() {
            self.offset = Some(offset as u64);
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ErrorKind::Unsupported(clause) => write!(f, "unsupported (ISO 32000-2 {clause}): {}", self.message)?,
            kind => write!(f, "{kind:?} (ISO 32000-2 {}): {}", kind.clause(), self.message)?,
        }
        if let Some(offset) = self.offset {
            write!(f, " at byte {offset}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new(ErrorKind::Io(e.to_string()), "I/O error")
    }
}

/// Result alias used throughout Telchar.
pub type Result<T> = std::result::Result<T, Error>;
