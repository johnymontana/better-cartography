//! Writes the JSON Schemas generated from the `carto-core` types to
//! `schemas/` at the repository root (#173):
//!
//! ```sh
//! cargo run -p carto-core --example schemas            # rewrite them
//! cargo run -p carto-core --example schemas -- --check # exit 1 if any is stale
//! ```
//!
//! `cargo test` fails while a committed schema differs from the generated
//! one, so CI catches a type change that was not followed by this.

use std::path::PathBuf;
use std::process::ExitCode;

use carto_core::schema;

fn main() -> ExitCode {
    let check = std::env::args().skip(1).any(|a| a == "--check");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../schemas");
    let mut stale = false;
    for (file, generate) in schema::FILES {
        let path = dir.join(file);
        let contents = schema::to_file_contents(&generate());
        let current = std::fs::read_to_string(&path).ok();
        if current.as_deref() == Some(contents.as_str()) {
            println!("up to date  schemas/{file}");
        } else if check {
            println!("stale       schemas/{file}");
            stale = true;
        } else {
            if let Err(e) = std::fs::write(&path, contents) {
                eprintln!("cannot write {}: {e}", path.display());
                return ExitCode::FAILURE;
            }
            println!("wrote       schemas/{file}");
        }
    }
    if stale {
        eprintln!("run `cargo run -p carto-core --example schemas` from engine/ and commit");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
