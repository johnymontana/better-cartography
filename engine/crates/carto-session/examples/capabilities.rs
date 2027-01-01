//! Writes the capability manifest (#321, ADR 0012) and its JSON Schema to
//! `schemas/` at the repository root:
//!
//! ```sh
//! cargo run -p carto-session --example capabilities            # rewrite them
//! cargo run -p carto-session --example capabilities -- --check # exit 1 if any is stale
//! ```
//!
//! `cargo test -p carto-session` fails while a committed file differs from
//! the generated one, so CI catches a row change that was not followed by
//! this.

use std::path::PathBuf;
use std::process::ExitCode;

use carto_session::capabilities;

fn main() -> ExitCode {
    let check = std::env::args().skip(1).any(|a| a == "--check");
    if let Err(problems) = capabilities::validate() {
        eprintln!("the capability manifest is invalid:");
        for p in problems {
            eprintln!("  {p}");
        }
        return ExitCode::FAILURE;
    }
    let counts: Vec<String> = capabilities::counts_by_state()
        .iter()
        .map(|(state, n)| format!("{state} {n}"))
        .collect();
    println!(
        "{} operations: {}",
        capabilities::manifest().len(),
        counts.join(", ")
    );
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../schemas");
    let mut stale = false;
    for (file, contents) in capabilities::files()
        .into_iter()
        .chain(carto_core::schema::published::schema::files())
    {
        let path = dir.join(file);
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
        eprintln!(
            "run `cargo run -p carto-session --example capabilities` from engine/ and commit"
        );
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
