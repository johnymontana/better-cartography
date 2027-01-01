//! Format 1.0 reference implementation for the platform-independent Reader fixtures.
mod container;
pub mod field;
pub mod fixtures;
mod map;
pub mod pixels;
pub mod spatial;
pub use map::{Reader, Writer, verify};
