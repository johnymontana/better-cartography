use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=shaders/classic.metal");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let source = fs::read("shaders/classic.metal").expect("terrain shader source");
    let mut hash = Sha256::new();
    hash.update(&source);
    hash.update(b"metallib-r1-no-fast-math-macos27");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let air = out.join("terrain.air");
        let lib = out.join("terrain.metallib");
        let version = Command::new("xcrun")
            .args(["--sdk", "macosx", "metal", "--version"])
            .output()
            .expect("Xcode Metal toolchain");
        hash.update(version.stdout);
        for (tool, args) in [
            (
                "metal",
                vec![
                    format!(
                        "-fmodules-cache-path={}",
                        out.join("module-cache").display()
                    ),
                    "-std=metal3.2".into(),
                    "-fno-fast-math".into(),
                    "-mmacosx-version-min=27.0".into(),
                    "-c".into(),
                    "shaders/classic.metal".into(),
                    "-o".into(),
                    air.display().to_string(),
                ],
            ),
            (
                "metal",
                vec![
                    air.display().to_string(),
                    "-o".into(),
                    lib.display().to_string(),
                ],
            ),
        ] {
            let status = Command::new("xcrun")
                .args(["--sdk", "macosx", tool])
                .args(args)
                .status()
                .expect("run Xcode Metal toolchain");
            assert!(
                status.success(),
                "terrain {tool} failed; install Xcode MetalToolchain"
            );
        }
        hash.update(fs::read(lib).expect("compiled metallib"));
    }
    println!(
        "cargo:rustc-env=CARTO_TERRAIN_KERNEL_ID={:x}",
        hash.finalize()
    );
}
