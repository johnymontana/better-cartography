// Probe the installed native libraries without building another SQLite.
use std::env;

fn main() {
    let hand = env::var_os("CARGO_FEATURE_RUSQLITE").is_none();
    println!("cargo:rustc-check-cfg=cfg(static_control)");
    println!("cargo:rerun-if-env-changed=S4_STATIC_CONTROL");
    println!("cargo:rerun-if-env-changed=GDAL_STATIC");
    if env::var("CARGO_CFG_TARGET_OS").unwrap() == "ios" {
        // As in #1501, link the SDK's libsqlite3.tbd, never Homebrew.
        if hand {
            println!("cargo:rustc-link-lib=sqlite3");
        }
    } else if env::var_os("S4_STATIC_CONTROL").is_some() {
        // A control with the installed PROJ and SQLite archives. No static GDAL.
        println!("cargo:rustc-cfg=static_control");
        println!("cargo:rerun-if-env-changed=SQLITE3_LIB_DIR");
        println!(
            "cargo:rustc-link-search=native={}",
            env::var("SQLITE3_LIB_DIR").unwrap()
        );
        println!("cargo:rustc-link-lib=static=proj");
        if hand {
            println!("cargo:rustc-link-lib=static=sqlite3");
        }
        pkg_config::probe_library("libtiff-4").unwrap();
        for lib in ["c++", "curl", "z"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    } else {
        let mut config = pkg_config::Config::new();
        if env::var_os("GDAL_STATIC").is_some() {
            config.statik(true);
        }
        config.probe("gdal").unwrap();
        config.probe("proj").unwrap();
        if hand {
            config.probe("sqlite3").unwrap();
        }
    }
}
