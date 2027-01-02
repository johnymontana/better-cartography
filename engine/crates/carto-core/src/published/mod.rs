//! Published map and field return formats, version 1.0. No Reader has shipped.
//! The algorithms here operate on validated numbers and bytes, without SQLite.
pub mod command;
pub mod compose;
pub mod field;
pub mod idgrid;
pub mod integrity;
pub mod lattice;
pub mod manifest;
pub mod profile;
pub mod schema;
pub mod tiles;

#[cfg(test)]
mod publish_profile_tests;

pub use field::FieldManifest;
pub use manifest::Manifest;
pub use schema::{FORMAT_MAJOR, FORMAT_MINOR, KNOWN_REQUIRES, RELEASED_READER};
