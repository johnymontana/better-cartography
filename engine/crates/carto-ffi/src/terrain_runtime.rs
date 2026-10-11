//! Resource capability adapter; this does not acquire the Engine/session lock.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainExecutorKernelInfo {
    pub sha256: String,
    pub build_id: String,
    pub bytes: u64,
}
#[uniffi::export]
pub fn terrain_executor_kernel_info() -> TerrainExecutorKernelInfo {
    let info = carto_session::terrain_execution::compiled_kernel_info();
    TerrainExecutorKernelInfo {
        sha256: info.sha256,
        build_id: info.build_id,
        bytes: info.bytes,
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn ffi_retains_the_actual_embedded_kernel_and_stable_hash() {
        let a = super::terrain_executor_kernel_info();
        let b = super::terrain_executor_kernel_info();
        assert_eq!(a.sha256, b.sha256);
        assert_eq!(a.sha256.len(), 64);
        assert!(a.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(a.build_id.len(), 64);
        if cfg!(target_os = "macos") {
            assert!(a.bytes > 1024, "packaged metallib must be present");
        }
    }
}
