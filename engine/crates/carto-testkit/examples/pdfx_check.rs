//! The internal PDF/X-4 checklist (#899, ADR 0016 appendix) on PDF files:
//!
//! ```sh
//! cargo run -p carto-testkit --features pdfx --example pdfx_check -- x.pdf [y.pdf …]
//! ```
//!
//! Prints one line a requirement and exits 1 when a file fails one; exits 2
//! without qpdf. Not a PDF/X validator: see `carto_testkit::pdfx`.

use std::path::PathBuf;
use std::process::ExitCode;

use carto_testkit::pdfx;

fn main() -> ExitCode {
    let files: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    if files.is_empty() {
        eprintln!("usage: pdfx_check <file.pdf>…");
        return ExitCode::from(2);
    }
    let Some(version) = pdfx::qpdf_version() else {
        eprintln!("qpdf is not installed: the checklist reads files with qpdf --json");
        return ExitCode::from(2);
    };
    let mut failed = false;
    for file in &files {
        let report = pdfx::check_file(file).expect("qpdf was found above");
        println!("{} ({version}):", file.display());
        print!("{}", report.text());
        println!(
            "{}\n",
            if report.passed() {
                "every checklist requirement is met (internal checklist, not a PDF/X validator)"
            } else {
                "FAILED"
            }
        );
        failed |= !report.passed();
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
