use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=shaders");
    let mut sources: Vec<_> = fs::read_dir("shaders")
        .expect("terrain shaders")
        .map(|entry| entry.expect("shader directory entry").path())
        .filter(|path| path.is_file())
        .collect();
    sources.sort();
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let mut hash = Sha256::new();
    for source in &sources {
        println!("cargo:rerun-if-changed={}", source.display());
        hash.update(
            source
                .file_name()
                .expect("shader filename")
                .as_encoded_bytes(),
        );
        hash.update(fs::read(source).expect("terrain shader source/header"));
    }
    hash.update(b"metallib-r1-no-fast-math-macos27");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let lib = out.join("terrain.metallib");
        let version = Command::new("xcrun")
            .args(["--sdk", "macosx", "metal", "--version"])
            .output()
            .expect("Xcode Metal toolchain");
        assert!(version.status.success(), "Metal version query failed");
        hash.update(version.stdout);
        let mut airs = Vec::new();
        for source in sources
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "metal"))
        {
            let air = out
                .join(source.file_name().expect("shader filename"))
                .with_extension("air");
            let status = Command::new("xcrun")
                .args(["--sdk", "macosx", "metal"])
                .arg(format!(
                    "-fmodules-cache-path={}",
                    out.join("module-cache").display()
                ))
                .args([
                    "-std=metal3.2",
                    "-fno-fast-math",
                    "-mmacosx-version-min=27.0",
                    "-c",
                ])
                .arg(source)
                .arg("-o")
                .arg(&air)
                .status()
                .expect("compile Metal shader");
            assert!(
                status.success(),
                "terrain shader failed: {}",
                source.display()
            );
            airs.push(air);
        }
        let status = Command::new("xcrun")
            .args(["--sdk", "macosx", "metal"])
            .args(&airs)
            .arg("-o")
            .arg(&lib)
            .status()
            .expect("link terrain metallib");
        assert!(status.success(), "terrain metallib link failed");
        hash.update(fs::read(lib).expect("compiled metallib"));
    }
    println!(
        "cargo:rustc-env=CARTO_TERRAIN_KERNEL_ID={:x}",
        hash.finalize()
    );
}
