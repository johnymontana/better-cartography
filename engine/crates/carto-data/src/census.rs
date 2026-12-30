//! A national Census ZIP is a flat Shapefile with two ISO metadata records.
//! Validate the pinned central directory before opening the archive, then
//! check every size and CRC, including the XML which is never handed to GDAL.

use crate::{DataError, Database, quote_ident};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MEMBERS: [&str; 7] = [
    "shp",
    "shx",
    "dbf",
    "cpg",
    "prj",
    "shp.iso.xml",
    "shp.ea.iso.xml",
];
const LIMIT: u64 = 160 << 20;

pub struct CensusZip<'a> {
    pub stem: &'a str,
    pub bytes: u64,
    pub directory_bytes: u64,
    pub directory_sha256: &'a str,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Census archive differs from its published structure, size, checksum or encoding",
    )
}

impl CensusZip<'_> {
    /// `directory` is a new private child of the acquisition staging area.
    pub fn unpack(
        &self,
        path: &Path,
        directory: &Path,
        cancelled: impl Fn() -> bool,
        reserve: impl FnOnce(u64) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        let mut file = File::open(path)?;
        if self.stem.is_empty()
            || !self
                .stem
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || file.metadata()?.len() != self.bytes
            || self.bytes > LIMIT
            || !(22..=4096).contains(&self.directory_bytes)
        {
            return Err(invalid());
        }
        file.seek(SeekFrom::End(-(self.directory_bytes as i64)))?;
        let mut directory_data = vec![0u8; self.directory_bytes as usize];
        file.read_exact(&mut directory_data)?;
        if format!("{:x}", Sha256::digest(&directory_data)) != self.directory_sha256 {
            return Err(invalid());
        }
        let mut zip = zip::ZipArchive::new(file).map_err(|_| invalid())?;
        if zip.len() != MEMBERS.len()
            || zip.has_overlapping_files().map_err(|_| invalid())?
            || zip.decompressed_size().is_none_or(|n| n > LIMIT as u128)
        {
            return Err(invalid());
        }
        let mut total = 0;
        let mut names = Vec::new();
        for ext in MEMBERS {
            let name = format!("{}.{ext}", self.stem);
            let entry = zip.by_name(&name).map_err(|_| invalid())?;
            if !entry.is_file()
                || entry.is_symlink()
                || entry.enclosed_name().is_none()
                || entry.name() != name
                || entry.size() == 0
                || (ext == "cpg" && entry.size() != 5)
            {
                return Err(invalid());
            }
            if !ext.ends_with("xml") {
                total += entry.size();
            }
            names.push(name);
        }
        reserve(total)?;
        fs::create_dir(directory)?;
        let mut buffer = vec![0; 64 * 1024];
        for name in names {
            let mut entry = zip.by_name(&name).map_err(|_| invalid())?;
            let mut writer = if name.ends_with("xml") {
                None
            } else {
                Some(File::create_new(directory.join(&name))?)
            };
            let mut remaining = entry.size();
            loop {
                if cancelled() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let n = entry.read(&mut buffer).map_err(|_| invalid())?;
                if n == 0 {
                    break;
                }
                remaining = remaining.checked_sub(n as u64).ok_or_else(invalid)?;
                if let Some(file) = &mut writer {
                    file.write_all(&buffer[..n])?;
                }
            }
            if remaining != 0 {
                return Err(invalid());
            }
        }
        let shape = directory.join(format!("{}.shp", self.stem));
        if fs::read(shape.with_extension("cpg"))? != b"UTF-8" {
            return Err(invalid());
        }
        Ok(shape)
    }
}

impl Database {
    /// Validate each key against its FIPS components and qualified identifier.
    /// Keep feature order for comparison with the imported GEOID sequence.
    /// Absolute rowids may change when the clipped database is repacked.
    pub fn census_geoids(&self, table: &str, county: bool) -> Result<Vec<String>, DataError> {
        let fail = || {
            DataError::Other("Census GEOID must match text STATEFP, COUNTYFP where applicable, and GEOIDFQ on every boundary.".into())
        };
        let (width, parts, level) = if county {
            (5, "STATEFP || COUNTYFP", "050")
        } else {
            (2, "STATEFP", "040")
        };
        let columns = self.describe(table)?;
        for name in ["GEOID", "GEOIDFQ", "STATEFP", "COUNTYFP"] {
            if (county || name != "COUNTYFP")
                && !columns
                    .iter()
                    .any(|c| c.name == name && c.data_type == "VARCHAR")
            {
                return Err(fail());
            }
        }
        let sql = format!(
            "SELECT CASE WHEN regexp_full_match(GEOID,'[0-9]{{{width}}}') AND GEOID=({parts})
              AND length(STATEFP)=2 AND GEOIDFQ=('{level}0000US' || GEOID) THEN GEOID END
             FROM {} ORDER BY rowid LIMIT 4097",
            quote_ident(table)
        );
        let rows: Vec<Option<String>> = self.run(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            stmt.query_map([], |r| r.get(0))?.collect()
        })?;
        if rows.len() > 4096 || rows.is_empty() {
            return Err(fail());
        }
        rows.into_iter().map(|v| v.ok_or_else(fail)).collect()
    }

    /// The table has already passed the usual geometry diagnostics. Check
    /// every key on that same private copy before area filtering or clipping.
    pub fn census_keys_valid(
        &self,
        table: &str,
        geometry: &str,
        county: bool,
    ) -> Result<bool, DataError> {
        let (width, parts, level) = if county {
            (5, "STATEFP || COUNTYFP", "050")
        } else {
            (2, "STATEFP", "040")
        };
        let sql = format!(
            "SELECT count(DISTINCT GEOID)=count(*) AND count(*) FILTER (WHERE (
           regexp_full_match(GEOID,'[0-9]{{{width}}}') AND GEOID=({parts}) AND length(STATEFP)=2
           AND GEOIDFQ=('{level}0000US' || GEOID) AND ALAND>=0 AND AWATER>=0
           AND NAME<>'' AND NOT contains(NAME,'�')
           AND ST_GeometryType({}) IN ('POLYGON','MULTIPOLYGON')
        ) IS NOT TRUE)=0 FROM {}",
            quote_ident(geometry),
            quote_ident(table)
        );
        self.run(|conn| conn.query_row(&sql, [], |row| row.get(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::{ZipWriter, write::SimpleFileOptions};

    // Exercise extraction independently of fetched data, GDAL, the job
    // machinery and any optional whole-file SHA-256.
    fn pack(unsafe_name: bool, encoding: &[u8]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for ext in MEMBERS {
            let name = if unsafe_name && ext == "shx" {
                "../boundary.shx".into()
            } else {
                format!("boundary.{ext}")
            };
            writer
                .start_file(
                    name,
                    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
                )
                .unwrap();
            writer
                .write_all(if ext == "cpg" { encoding } else { b"member" })
                .unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn unpack(bytes: &[u8], cancel: bool) -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("source.zip");
        let out = dir.path().join("out");
        fs::write(&path, bytes)?;
        let start = bytes.windows(4).position(|p| p == b"PK\x01\x02").unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes[start..]));
        let zip = CensusZip {
            stem: "boundary",
            bytes: bytes.len() as u64,
            directory_bytes: (bytes.len() - start) as u64,
            directory_sha256: &digest,
        };
        let shape = zip.unpack(
            &path,
            &out,
            || cancel,
            |n| {
                assert_eq!(n, 4 * 6 + 5);
                Ok(())
            },
        )?;
        assert_eq!(fs::read(shape)?, b"member");
        assert_eq!(
            out.read_dir()?.count(),
            5,
            "XML must remain outside the GDAL path"
        );
        Ok(())
    }

    #[test]
    fn census_join_rejects_swapped_geoids_with_unchanged_key_set() {
        let Ok(db) = Database::open_in_memory() else {
            return;
        };
        db.run(|conn| {
            conn.execute_batch(
                "CREATE TABLE counties AS SELECT * FROM
          (VALUES ('01','001','01001','0500000US01001'), ('01','003','01003','0500000US01003'))
            t(STATEFP,COUNTYFP,GEOID,GEOIDFQ)",
            )
        })
        .unwrap();
        assert_eq!(
            db.census_geoids("counties", true).unwrap(),
            ["01001", "01003"]
        );
        db.run(|conn| {
            conn.execute_batch(
                "UPDATE counties SET GEOID=CASE WHEN GEOID='01001' THEN '01003' ELSE '01001' END",
            )
        })
        .unwrap();
        assert!(db.census_geoids("counties", true).is_err());
        db.run(|conn| conn.execute_batch("UPDATE counties SET COUNTYFP=right(GEOID,3)"))
            .unwrap();
        assert!(db.census_geoids("counties", true).is_err());
        db.run(|conn| conn.execute_batch("UPDATE counties SET GEOIDFQ='0500000US' || GEOID"))
            .unwrap();
        // Restoring consistency must not conceal the swap from the ACS caller.
        assert_eq!(
            db.census_geoids("counties", true).unwrap(),
            ["01003", "01001"]
        );
    }

    #[test]
    fn census_zip_checks_the_last_member_and_keeps_metadata_out_of_gdal() {
        let mut bytes = pack(false, b"UTF-8");
        unpack(&bytes, false).unwrap();
        assert_eq!(
            unpack(&bytes, true).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        let pos = bytes.windows(6).rposition(|p| p == b"member").unwrap();
        bytes[pos] ^= 1;
        for bad in [bytes, pack(true, b"UTF-8"), pack(false, b"ascii")] {
            assert_eq!(
                unpack(&bad, false).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
