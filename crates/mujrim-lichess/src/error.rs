use std::fmt;

/// What went wrong, in words for a person. No token is ever part of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Lichess could not be reached, or the connection broke.
    Connection,
    /// Lichess has trouble of its own.
    Trouble,
    /// Too many requests, also after waiting.
    Busy,
    /// The token is no longer valid.
    SignedOut,
    /// The account or its token may not do this.
    Forbidden(String),
    Missing,
    /// What Lichess says against it, or what it would say.
    Refused(String),
    Unreadable,
    Stopped,
    /// Nobody answered in the browser in time.
    TooLate,
    /// A file on this computer.
    File(String),
}

impl Error {
    /// Whether the same may work a little later.
    pub const fn passes(&self) -> bool {
        matches!(
            self,
            Self::Connection | Self::Trouble | Self::Busy | Self::Unreadable
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Connection => "Lichess could not be reached. Check the connection and try again.",
            Self::Trouble => "Lichess has trouble at the moment. Try again in a few minutes.",
            Self::Busy => "Lichess is busy. Try again in a few minutes.",
            Self::SignedOut => "This account is signed out. Sign in again.",
            Self::Missing => "Lichess does not know this.",
            Self::Unreadable => "Lichess sent something unreadable. Try again.",
            Self::Stopped => "Stopped.",
            Self::TooLate => "Nobody answered in the browser. Try again.",
            Self::Forbidden(text) | Self::Refused(text) | Self::File(text) => text,
        })
    }
}

impl std::error::Error for Error {}
