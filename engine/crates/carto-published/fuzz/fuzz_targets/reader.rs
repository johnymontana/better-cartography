#![no_main]
//! Replay the small conformance databases with cargo fuzz run reader.
//! The harness always uses an isolated file, including for damaged input.
use carto_published::{field, verify};
use libfuzzer_sys::fuzz_target;
use std::io::Write;

fuzz_target!(|data: &[u8]| {
    if data.len() > 8 << 20 {
        return;
    }
    let mut file = tempfile::NamedTempFile::new().expect("private fuzz file");
    file.write_all(data).expect("write fuzz input");
    let _ = verify(file.path());
    let _ = field::describe(file.path());
});
