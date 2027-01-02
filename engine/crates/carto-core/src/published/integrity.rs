//! PM-05. Hash the original manifest and typed columns, including the key.
//! Framing separates table and row boundaries even for empty tables.
//! This detects corruption. It makes no claim about the author's identity.
use sha2::{Digest, Sha256};

pub struct DigestWriter(Sha256);

impl DigestWriter {
    pub fn new(manifest: &[u8]) -> Self {
        Self(Sha256::new_with_prefix(manifest))
    }

    pub fn table(&mut self, name: &str) {
        self.part(b'T', name.as_bytes());
    }

    pub fn row(&mut self) {
        self.0.update(b"R");
    }

    pub fn null(&mut self) {
        self.part(b'N', &[]);
    }

    pub fn integer(&mut self, value: i64) {
        self.part(b'I', &value.to_le_bytes());
    }

    pub fn real(&mut self, value: f64) {
        // SQLite can materialize an integer-affinity zero as positive zero.
        self.part(
            b'F',
            &if value == 0.0 { 0.0_f64 } else { value }.to_le_bytes(),
        );
    }

    pub fn text(&mut self, value: &str) {
        self.part(b'S', value.as_bytes());
    }

    pub fn blob(&mut self, value: &[u8]) {
        self.part(b'B', value);
    }

    fn part(&mut self, tag: u8, bytes: &[u8]) {
        self.0.update([tag]);
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_is_typed_and_little_endian() {
        let mut writer = DigestWriter::new(b"{}");
        writer.table("a");
        writer.row();
        writer.integer(1);
        writer.blob(&[]);
        writer.null();
        let expected = b"{}T\x01\0\0\0\0\0\0\0aRI\x08\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0B\0\0\0\0\0\0\0\0N\0\0\0\0\0\0\0\0";
        assert_eq!(writer.finish(), <[u8; 32]>::from(Sha256::digest(expected)));
    }
}
