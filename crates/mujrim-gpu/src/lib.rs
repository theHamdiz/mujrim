#![doc = env!("CARGO_PKG_DESCRIPTION")]

pub mod detect;

pub use detect::{GpuBackend, detect_best_backend, system_info, total_memory_mb};
