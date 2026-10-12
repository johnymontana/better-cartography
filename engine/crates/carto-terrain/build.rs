use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=shaders");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let mut sources: Vec<_> = fs::read_dir("shaders")
        .expect("terrain shader directory")
        .map(|entry| entry.expect("terrain shader entry").path())
        .filter(|path| path.is_file())
        .collect();
    sources.sort();
    let mut hash = Sha256::new();
    for source in &sources {
        println!("cargo:rerun-if-changed={}", source.display());
        hash.update(source.to_string_lossy().as_bytes());
        hash.update([0]);
        let bytes = fs::read(source).expect("terrain shader source");
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.update(b"metallib-r2-sorted-translation-units-no-fast-math-macos27");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let lib = out.join("terrain.metallib");
        let version = Command::new("xcrun")
            .args(["--sdk", "macosx", "metal", "--version"])
            .output()
            .expect("Xcode Metal toolchain");
        assert!(
            version.status.success(),
            "cannot inspect Xcode Metal compiler"
        );
        hash.update(version.stdout);
        let mut objects = Vec::new();
        for source in sources
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "metal"))
        {
            let air = out
                .join(source.file_name().expect("shader filename"))
                .with_extension("air");
            let args = vec![
                format!(
                    "-fmodules-cache-path={}",
                    out.join("module-cache").display()
                ),
                "-std=metal3.2".into(),
                "-fno-fast-math".into(),
                "-mmacosx-version-min=27.0".into(),
                "-c".into(),
                source.display().to_string(),
                "-o".into(),
                air.display().to_string(),
            ];
            let status = Command::new("xcrun")
                .args(["--sdk", "macosx", "metal"])
                .args(args)
                .status()
                .expect("run Xcode Metal toolchain");
            assert!(
                status.success(),
                "terrain Metal compilation failed; install Xcode MetalToolchain"
            );
            objects.push(air);
        }
        assert!(
            !objects.is_empty(),
            "terrain needs at least one Metal source"
        );
        let status = Command::new("xcrun")
            .args(["--sdk", "macosx", "metal"])
            .args(&objects)
            .arg("-o")
            .arg(&lib)
            .status()
            .expect("link terrain Metal library");
        assert!(status.success(), "terrain Metal library linking failed");
        hash.update(fs::read(lib).expect("compiled metallib"));
    }
    println!(
        "cargo:rustc-env=CARTO_TERRAIN_KERNEL_ID={:x}",
        hash.finalize()
    );
}
