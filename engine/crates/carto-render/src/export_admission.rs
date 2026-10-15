//! Per-export application allocation/work admission. This is shared by the
//! scene builders, not a new drawing algorithm or a claim about native RSS.
use crate::RenderError;
use carto_terrain::TerrainReadControl;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const MEMORY_CHUNK: u64 = 1 << 20;
struct RetainedMemory {
    bytes: u64,
    grants: Vec<carto_terrain::TerrainMemoryReservation>,
}

pub struct ExportSceneAdmission {
    control: TerrainReadControl,
    limit: u64,
    used: AtomicU64,
    memory: Option<Mutex<RetainedMemory>>,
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
            memory: None,
        }
    }
    /// Back admitted growth incrementally with two bytes of retained workspace
    /// per byte of work allowance. The caller keeps this admission alive until
    /// all output it backed is dropped. Ordinary pre-reserved IR is unchanged.
    pub fn with_retained_memory(
        control: TerrainReadControl,
        limit: u64,
    ) -> Result<Self, RenderError> {
        limit
            .checked_mul(2)
            .ok_or_else(|| RenderError::Build("export memory allowance overflow".into()))?;
        let capacity = usize::try_from(limit.div_ceil(MEMORY_CHUNK))
            .map_err(|_| RenderError::Build("export grant capacity overflow".into()))?;
        let mut grants = Vec::new();
        grants
            .try_reserve_exact(capacity)
            .map_err(|error| RenderError::Build(error.to_string()))?;
        Ok(Self {
            memory: Some(Mutex::new(RetainedMemory { bytes: 0, grants })),
            ..Self::new(control, limit)
        })
    }
    pub fn check(&self) -> Result<(), RenderError> {
        self.control
            .check_cancelled()
            .map_err(|e| RenderError::Build(e.to_string()))
    }
    pub fn charge(&self, bytes: u64, context: &str) -> Result<(), RenderError> {
        self.check()?;
        let previous = self.used.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used|used.checked_add(bytes).filter(|next|*next<=self.limit))
            .map_err(|_|RenderError::Build(format!("export {context} exceeds the admitted scene expansion budget; simplify this style/geometry or reduce the extent")))?;
        if let Some(memory) = &self.memory {
            // Reserve before the caller grows a buffer. At most one grant per
            // chunk is retained; the vector's fixed capacity was set above.
            let target = (previous + bytes)
                .div_ceil(MEMORY_CHUNK)
                .saturating_mul(MEMORY_CHUNK)
                .min(self.limit)
                * 2;
            let mut memory = memory.lock().unwrap_or_else(|error| error.into_inner());
            if target > memory.bytes {
                let grant = self
                    .control
                    .reserve_bytes(target - memory.bytes)
                    .map_err(|error| RenderError::Build(error.to_string()))?;
                memory.grants.push(grant);
                memory.bytes = target;
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use carto_terrain::TerrainMemoryBudget;

    #[test]
    fn retained_admission_reserves_chunks_before_growth_and_releases_every_owner() {
        let budget = TerrainMemoryBudget::new(8 << 20, u64::MAX).unwrap();
        let admission =
            ExportSceneAdmission::with_retained_memory(budget.control(), 3 << 20).unwrap();
        assert_eq!(budget.used_bytes(), 0);
        admission.charge(1, "tiny XML").unwrap();
        assert_eq!(budget.used_bytes(), 2 << 20);
        admission.charge(MEMORY_CHUNK - 1, "same chunk").unwrap();
        assert_eq!(budget.used_bytes(), 2 << 20);
        admission.charge(1, "next chunk").unwrap();
        assert_eq!(budget.used_bytes(), 4 << 20);
        admission
            .charge(2 * MEMORY_CHUNK - 1, "last chunk")
            .unwrap();
        assert_eq!(budget.used_bytes(), 6 << 20);
        assert!(admission.charge(1, "work ceiling").is_err());
        assert_eq!(budget.used_bytes(), 6 << 20);
        drop(admission);
        assert_eq!(budget.used_bytes(), 0);
    }

    #[test]
    fn retained_admission_refuses_real_budget_pressure_before_buffer_growth() {
        let budget = TerrainMemoryBudget::new(3 << 20, u64::MAX).unwrap();
        let control = budget.control();
        let admission =
            ExportSceneAdmission::with_retained_memory(control.clone(), 4 << 20).unwrap();
        let mut output = Vec::<u8>::new();
        admission
            .reserve(&mut output, 400_000, "XML buffer")
            .unwrap();
        let capacity = output.capacity();
        assert_eq!(budget.used_bytes(), 2 << 20);
        assert!(
            admission
                .reserve(&mut output, 900_000, "XML buffer")
                .is_err()
        );
        assert_eq!(output.capacity(), capacity, "refusal preceded allocation");
        assert_eq!(budget.used_bytes(), 2 << 20);
        control.cancel();
        assert!(admission.charge(1, "stopped XML").is_err());
        drop(admission);
        assert_eq!(budget.used_bytes(), 0);
    }
}
