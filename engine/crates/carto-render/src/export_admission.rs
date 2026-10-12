//! Per-export application allocation/work admission. This is shared by the
//! scene builders, not a new drawing algorithm or a claim about native RSS.
use crate::RenderError;
use carto_terrain::TerrainReadControl;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct ExportSceneAdmission {
    control: TerrainReadControl,
    limit: u64,
    used: AtomicU64,
}
impl ExportSceneAdmission {
    /// The Session caller holds a matching reservation through the retained IR.
    /// Input-row allowance is separate; this counter covers expanded Rust IR,
    /// candidates, temporary copies, and bounded parser/generator workspace.
    pub fn new(control: TerrainReadControl, limit: u64) -> Self {
        Self {
            control,
            limit,
            used: AtomicU64::new(0),
        }
    }
    pub fn check(&self) -> Result<(), RenderError> {
        self.control
            .check_cancelled()
            .map_err(|e| RenderError::Build(e.to_string()))
    }
    pub fn charge(&self, bytes: u64, context: &str) -> Result<(), RenderError> {
        self.check()?;
        self.used.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used|used.checked_add(bytes).filter(|next|*next<=self.limit))
            .map_err(|_|RenderError::Build(format!("export {context} exceeds the admitted scene expansion budget; simplify this style/geometry or reduce the extent")))?;
        Ok(())
    }
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }
    pub fn remaining(&self) -> u64 {
        self.limit.saturating_sub(self.used())
    }
    /// Fallible growth with allocator slack admitted before reserving. Callers
    /// may instead pre-count a generator's entire fixed output and charge once.
    pub fn reserve<T>(
        &self,
        values: &mut Vec<T>,
        additional: usize,
        context: &str,
    ) -> Result<(), RenderError> {
        let needed = values
            .len()
            .checked_add(additional)
            .ok_or_else(|| RenderError::Build("export capacity overflow".into()))?;
        if needed <= values.capacity() {
            return self.check();
        }
        let limit = needed
            .checked_mul(2)
            .and_then(|n| n.checked_add(8))
            .ok_or_else(|| RenderError::Build("export capacity overflow".into()))?;
        let bytes = limit
            .checked_mul(std::mem::size_of::<T>())
            .ok_or_else(|| RenderError::Build("export allocation size overflow".into()))?;
        self.charge(bytes as u64, context)?;
        values
            .try_reserve_exact(additional)
            .map_err(|e| RenderError::Build(e.to_string()))?;
        if values.capacity() > limit {
            return Err(RenderError::Build(
                "export allocator exceeds admitted capacity".into(),
            ));
        }
        Ok(())
    }
}
