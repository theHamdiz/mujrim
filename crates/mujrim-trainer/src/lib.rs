//! Training data for the networks of Mujrim: games of our own engine or of any UCI engine, public
//! data sets, and the tools that decode, mix and clean them. `mujrim-distill` trains on it.
//!
//! ```bash
//! mujrim train datagen --games 1000 --depth 8 --output gendata/data.txt
//! mujrim train corpus --stage 1
//! ```

pub mod config;
pub mod datagen;
pub mod dataset;
pub mod formats;
pub mod ingest;
pub mod job;
pub mod lc0;
pub mod merge;
pub mod uci_selfplay;

pub use updater::datasets as catalog;
pub use updater::{corpus, progress};
