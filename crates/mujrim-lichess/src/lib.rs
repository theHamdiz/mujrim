//! Lichess without a window: signing in, games of a person on the Board API, and bots.
//!
//! [`Login`] asks a person for an account in the browser and [`Keyring`] keeps it. A [`Client`]
//! makes the calls. [`Seat`] is one side of a game that goes on, with everything known about it.
//! [`Bot`] runs a whole bot account with a [`Thinker`] that finds the moves, such as a
//! [`UciThinker`].

mod api;
mod bot;
mod error;
mod game;
mod http;
mod keyring;
mod login;
mod names;
mod rules;
mod seat;
#[cfg(any(test, feature = "test-server"))]
pub mod server;
mod stream;
mod uci;

pub use api::{Answer, Challenge, GameInfo, Pace, Perf, Player, Profile, Seeking, Terms};
pub use bot::{
    Bot, BotSettings, Brake, Challenging, Choice, Report, Stopping, Thinker, Thinkers, Turn,
};
pub use error::Error;
pub use game::{ChatLine, Clock, Game, Gone};
pub use http::{Client, Site};
pub use keyring::{Account, Keyring, Token};
pub use login::{Login, forget};
pub use names::{Api, Reason, Room, Ruleset, Scope, Speed, Status};
pub use rules::{Acceptance, Load};
pub use seat::{Calls, News, Seat};
pub use stream::{Event, Events, Feed, Heard};
pub use uci::{Giving, UciEngine, UciThinker};
