//! Durable terrain contracts. Computation and native CRS inspection live below
//! the session in `carto-terrain`/`carto-data`, not in this I/O-free model.
mod legacy;
mod model;
mod preparation;
mod retouch;
mod validation;

pub use legacy::{LegacyTerrainNode, LegacyTerrainPipeline};
pub use model::*;
pub use preparation::*;
pub use retouch::*;
pub use validation::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mask_tests;
