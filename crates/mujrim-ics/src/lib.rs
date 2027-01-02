//! Chess servers in the manner of the Free Internet Chess Server, without a window.
//!
//! They are spoken with in lines of text. [`visit`] signs in, as a guest or with a name, and tells
//! what happens as [`News`]. [`Visit`] is what the connection hangs on: it sends commands, and
//! ends everything when it is dropped. The connection is not encrypted, because these servers
//! have no other.

mod game;
mod line;
#[cfg(any(test, feature = "test-server"))]
pub mod server;
mod session;
mod wire;

pub use game::{Clock, End, Game, Player};
pub use line::{About, Offer, Seek};
pub use session::{Guest, News, Trouble, Visit, visit};

/// The Free Internet Chess Server.
pub const FICS: &str = "freechess.org:5000";
