//! Frozen USGS GNIS Montana lookout *name candidates*. Nothing in this file
//! identifies an operational watch, a tower height or a current structure.
//!
//! The frozen preview is the serialization of `extract(full_archive)`. To
//! reproduce it, download `URL`, verify `SOURCE_HASH`, and run the
//! `frozen_gnis_rows_preserve_distinct_site_ids_and_unknowns` test with
//! `CARTO_GNIS_MONTANA_ARCHIVE` set to that file. It compares every original
//! candidate line and its upstream position, including BOM and CRLF bytes.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

pub const DATASET: &str = "gnis.montana-lookout-sites";
pub const FFLA_DATASET: &str = "ffla.montana-lookouts";
pub const URL: &str = "https://prd-tnm.s3.amazonaws.com/StagedProducts/GeographicNames/Archive/MainDomestic/MT_Features_20210825.txt";
pub const RELEASE: &str = "2021-08-25";
pub const RIGHTS_URL: &str =
    "https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits";
pub const ATTRIBUTION: &str = "U.S. Geological Survey, Geographic Names Information System, Montana legacy names, 25 August 2021.";
pub const SOURCE_HASH: &str = "1f059ffa84eb7598f189d9ab7f6b85a7da1b382a1a7581b6961357f439ceba5e";
pub const EXTRACT_HASH: &str = "5152880f0ff8821b170b886ab49f5c230c26e26add6f14d035213bc9248fceaf";
pub const SOURCE_BYTES: usize = 10_908_498;
pub const SOURCE_ROWS: u32 = 78_144;
pub const SELECTION: &str = "STATE_ALPHA = MT, FEATURE_CLASS = Locale or Tower, and the official name ends in a place prefix followed by Lookout, Lookout Station or Lookout Tower, ignoring case and a final (historical).";
const HEADER: &str = "FEATURE_ID|FEATURE_NAME|FEATURE_CLASS|STATE_ALPHA|STATE_NUMERIC|COUNTY_NAME|COUNTY_NUMERIC|PRIMARY_LAT_DMS|PRIM_LONG_DMS|PRIM_LAT_DEC|PRIM_LONG_DEC|SOURCE_LAT_DMS|SOURCE_LONG_DMS|SOURCE_LAT_DEC|SOURCE_LONG_DEC|ELEV_IN_M|ELEV_IN_FT|MAP_NAME|DATE_CREATED|DATE_EDITED";

/// Original complete lines, including their line endings, and their physical
/// line numbers in the pinned full archive. The first data line is number 2.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookoutExtract {
    pub source_rows: u32,
    pub header: String,
    pub rows: Vec<LookoutLine>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookoutLine {
    pub source_row: u32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LookoutRecord {
    pub site_id: String,
    pub source_key: String,
    pub name: String,
    pub county: String,
    pub feature_class: String,
    pub latitude: f64,
    pub longitude: f64,
    pub source_row: u32,
    pub record_url: String,
    pub historical_name: bool,
    pub structure_status: Option<String>,
    pub operational_status: Option<String>,
    pub observer_height_m: Option<f64>,
    pub raw: BTreeMap<String, String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LookoutDiagnostic {
    pub code: String,
    pub message: String,
    pub source_rows: Vec<u32>,
    pub source_keys: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LookoutInventory {
    pub dataset_id: String,
    pub release: String,
    pub source_url: String,
    pub retrieved_on: String,
    /// UTC receipt time of the archived upstream file used to freeze this catalog extract.
    pub retrieved_at_utc: String,
    /// Verification time of this acquired layer's source. Absent for the catalog preview.
    pub acquired_at_unix_s: Option<u64>,
    pub parser_version: u32,
    pub source_sha256: String,
    pub extract_sha256: String,
    pub source_rows: u32,
    pub selected_rows: usize,
    pub accepted_rows: usize,
    pub rejected_rows: usize,
    pub selection: String,
    pub attribution: String,
    pub rights_url: String,
    pub crs: String,
    pub limitations: Vec<String>,
    pub records: Vec<LookoutRecord>,
    pub diagnostics: Vec<LookoutDiagnostic>,
}

fn fields(line: &str) -> Result<Vec<&str>, String> {
    if !line.ends_with('\n') || line.len() > 4096 {
        return Err("A GNIS line is truncated or exceeds 4096 bytes".into());
    }
    let cols: Vec<_> = line.trim_end_matches(['\r', '\n']).split('|').collect();
    if cols.len() != 20 || cols.iter().any(|v| v.chars().any(char::is_control)) {
        return Err(
            "GNIS row has invalid control characters or a different number of columns".into(),
        );
    }
    Ok(cols)
}
fn selected(cols: &[&str]) -> bool {
    if cols[3] != "MT" || !matches!(cols[2], "Tower" | "Locale") {
        return false;
    }
    let name = cols[1].to_lowercase();
    let name = name.strip_suffix(" (historical)").unwrap_or(&name);
    [" lookout", " lookout tower", " lookout station"]
        .iter()
        .any(|s| {
            name.strip_suffix(s)
                .is_some_and(|prefix| !prefix.trim().is_empty())
        })
}
fn check_header(header: &str) -> Result<(), String> {
    if header.ends_with('\n')
        && header
            .trim_start_matches('\u{feff}')
            .trim_end_matches(['\n', '\r'])
            == HEADER
    {
        Ok(())
    } else {
        Err("GNIS header differs from the supported Montana 2021 schema".into())
    }
}
/// Parse the full release; a failed transfer, schema drift or damaged line is
/// an error, including damage to rows that might otherwise be filtered out.
pub fn extract(bytes: &[u8]) -> Result<LookoutExtract, String> {
    if bytes.len() > 12 * 1024 * 1024 {
        return Err("GNIS archive exceeds the 12 MiB limit".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "GNIS archive is not UTF-8")?;
    let mut lines = text.split_inclusive('\n');
    let header = lines.next().ok_or("Empty GNIS archive")?;
    check_header(header)?;
    let mut result = LookoutExtract {
        source_rows: 0,
        header: header.into(),
        rows: vec![],
    };
    for line in lines {
        result.source_rows += 1;
        if result.source_rows > 100_000 {
            return Err("GNIS archive exceeds 100,000 rows".into());
        }
        let source_row = result.source_rows + 1;
        let cols = fields(line).map_err(|e| format!("Line {source_row}: {e}"))?;
        if selected(&cols) {
            if result.rows.len() >= 1024 {
                return Err("GNIS selection exceeds 1,024 candidates".into());
            }
            result.rows.push(LookoutLine {
                source_row,
                text: line.into(),
            });
        }
    }
    Ok(result)
}
impl LookoutExtract {
    pub fn digest(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(self.header.as_bytes());
        for row in &self.rows {
            digest.update(row.text.as_bytes())
        }
        format!("{:x}", digest.finalize())
    }
    fn inspect(&self) -> Result<LookoutInventory, String> {
        check_header(&self.header)?;
        if self.rows.len() > 1024 || self.source_rows > 100_000 {
            return Err("GNIS snapshot exceeds the inspection limits".into());
        }
        let mut diagnostics = Vec::new();
        let mut records = Vec::new();
        let mut seen_rows = BTreeSet::new();
        let mut by_key = BTreeMap::<String, Vec<u32>>::new();
        for row in &self.rows {
            let cols = fields(&row.text)?;
            if row.source_row < 2
                || row.source_row > self.source_rows + 1
                || !seen_rows.insert(row.source_row)
                || !selected(&cols)
            {
                return Err(
                    "GNIS extract includes an invalid source line reference or an unselected row"
                        .into(),
                );
            }
            let key = cols[0];
            let note = |code: &str, message: &str| LookoutDiagnostic {
                code: code.into(),
                message: message.into(),
                source_rows: vec![row.source_row],
                source_keys: vec![key.into()],
            };
            if key.parse::<u32>().is_err()
                || key.starts_with('0')
                || !key.bytes().all(|c| c.is_ascii_digit())
            {
                diagnostics.push(note(
                    "invalid_key",
                    "Missing or noncanonical GNIS feature ID",
                ));
                continue;
            }
            by_key.entry(key.into()).or_default().push(row.source_row);
            let lat = cols[9];
            let lon = cols[10];
            if lat.is_empty() || lon.is_empty() {
                diagnostics.push(note(
                    "missing_coordinates",
                    "Both primary decimal coordinates are required",
                ));
                continue;
            }
            let (Ok(lat), Ok(lon)) = (lat.parse::<f64>(), lon.parse::<f64>()) else {
                diagnostics.push(note(
                    "invalid_coordinates",
                    "Primary coordinates are not decimal numbers",
                ));
                continue;
            };
            if !lat.is_finite() || !lon.is_finite() {
                diagnostics.push(note(
                    "invalid_coordinates",
                    "Primary coordinates must be finite",
                ));
                continue;
            }
            let montana = |latitude: f64, longitude: f64| {
                (44.25..=49.1).contains(&latitude) && (-116.25..=-103.9).contains(&longitude)
            };
            if !montana(lat, lon) {
                let code = if montana(lon, lat) {
                    "swapped_coordinates"
                } else if !(-90.0..=90.).contains(&lat) || !(-180.0..=180.).contains(&lon) {
                    "coordinates_out_of_range"
                } else {
                    "outside_montana_envelope"
                };
                diagnostics.push(note(
                    code,
                    "Primary coordinates fall outside the Montana screening envelope. The candidate was rejected.",
                ));
                continue;
            }
            let raw = HEADER
                .split('|')
                .zip(&cols)
                .map(|(k, v)| (k.into(), (*v).into()))
                .collect();
            records.push(LookoutRecord {
                site_id: format!("gnis:{key}"),
                source_key: key.into(),
                name: cols[1].into(),
                county: cols[5].into(),
                feature_class: cols[2].into(),
                latitude: lat,
                longitude: lon,
                source_row: row.source_row,
                record_url: format!("{URL}#line={}", row.source_row - 1),
                historical_name: cols[1].to_lowercase().ends_with(" (historical)"),
                structure_status: None,
                operational_status: None,
                observer_height_m: None,
                raw,
            });
        }
        for (key, rows) in by_key.iter().filter(|(_, rows)| rows.len() > 1) {
            diagnostics.push(LookoutDiagnostic {
                code: "duplicate_id".into(),
                message: "The GNIS feature ID occurs more than once. All its candidate rows require reconciliation.".into(),
                source_rows: rows.clone(),
                source_keys: vec![key.clone()],
            });
        }
        records.retain(|r| by_key[&r.source_key].len() == 1);
        records.sort_by(|a, b| a.source_key.cmp(&b.source_key));
        let mut groups = BTreeMap::<(&str, String), Vec<&LookoutRecord>>::new();
        for r in &records {
            groups
                .entry(("duplicate_name", r.name.to_lowercase()))
                .or_default()
                .push(r);
            groups
                .entry((
                    "duplicate_coordinates",
                    format!("{},{}", r.latitude, r.longitude),
                ))
                .or_default()
                .push(r);
        }
        for ((code, _), group) in groups.iter().filter(|(_, g)| g.len() > 1) {
            diagnostics.push(LookoutDiagnostic {
                code: (*code).into(),
                message:
                    "Separate GNIS feature IDs share this value. Each retains its source identity."
                        .into(),
                source_rows: group.iter().map(|r| r.source_row).collect(),
                source_keys: group.iter().map(|r| r.source_key.clone()).collect(),
            });
        }
        Ok(LookoutInventory {
            dataset_id: DATASET.into(),
            release: RELEASE.into(),
            source_url: URL.into(),
            retrieved_on: "2026-11-02".into(),
            retrieved_at_utc: "2026-11-02T00:33:47Z".into(),
            acquired_at_unix_s: None,
            parser_version: 1,
            source_sha256: SOURCE_HASH.into(),
            extract_sha256: self.digest(),
            source_rows: self.source_rows,
            selected_rows: self.rows.len(),
            accepted_rows: records.len(),
            rejected_rows: self.rows.len() - records.len(),
            selection: SELECTION.into(),
            attribution: ATTRIBUTION.into(),
            rights_url: RIGHTS_URL.into(),
            crs: "EPSG:4269".into(),
            limitations: vec![
                "This static USGS legacy gazetteer includes unmaintained administrative features. Alternate names, misspellings, bare Lookout, other feature classes and sites without the selected suffixes are outside this extract.".into(),
                "Coordinates are approximate GNIS primary feature positions in NAD83. Latitude 44.25–49.1 and longitude −116.25–−103.9 screen for gross errors.".into(),
                "The historical name qualifier supplies no evidence of structure condition or operation dates. GNIS record dates and terrain elevation supply no evidence of staffing or observer height.".into(),
                "FFLA publishes a separate Montana structure inventory. Its redistribution permission and horizontal datum are unverified. This extract contains only USGS records.".into()
            ],
            records,
            diagnostics,
        })
    }
    pub fn verified_inventory(&self) -> Result<LookoutInventory, String> {
        if self.source_rows != SOURCE_ROWS
            || self.digest() != EXTRACT_HASH
            || self != bundled_extract()
        {
            return Err("GNIS source extract differs from the frozen Montana release; reconcile the new source before adding it".into());
        }
        self.inspect()
    }
}
pub fn bundled_extract() -> &'static LookoutExtract {
    static EXTRACT: LazyLock<LookoutExtract> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../assets/lookouts/montana-2021.json"))
            .expect("valid frozen GNIS candidate extract")
    });
    &EXTRACT
}

/// Persisted with the vector layer in its ordinary immutable catalog source snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookoutDelivery {
    pub parser_version: u32,
    pub source_sha256: String,
    pub extract_sha256: String,
    pub retrieved_at_unix_s: u64,
    pub extract: LookoutExtract,
}
impl LookoutDelivery {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.parser_version != 1
            || self.source_sha256 != SOURCE_HASH
            || self.extract_sha256 != EXTRACT_HASH
        {
            return Err("Unsupported GNIS parser version or release fingerprint".into());
        }
        if self.retrieved_at_unix_s == 0 {
            return Err("The acquisition receipt has no verification timestamp".into());
        }
        if &self.extract != bundled_extract() {
            return Err("The retained GNIS raw records differ from the frozen extract".into());
        }
        Ok(())
    }

    pub fn inventory(&self) -> Result<LookoutInventory, String> {
        self.validate()?;
        let mut inventory = self.extract.inspect()?;
        inventory.acquired_at_unix_s = Some(self.retrieved_at_unix_s);
        Ok(inventory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_gnis_rows_preserve_distinct_site_ids_and_unknowns() {
        let archive = bundled_extract();
        let report = archive.verified_inventory().unwrap();
        assert_eq!(
            (
                report.source_rows,
                report.selected_rows,
                report.accepted_rows,
                report.rejected_rows
            ),
            (78_144, 82, 82, 0)
        );
        assert_eq!(report.extract_sha256, EXTRACT_HASH);
        let mut forged = archive.clone();
        forged.rows[0].source_row += 1;
        assert_eq!(forged.digest(), EXTRACT_HASH);
        assert!(
            forged.verified_inventory().is_err(),
            "byte hashes alone cannot attest row positions"
        );
        let first = report
            .records
            .iter()
            .find(|r| r.source_key == "768985")
            .unwrap();
        assert_eq!(
            (
                first.name.as_str(),
                first.county.as_str(),
                first.latitude,
                first.longitude
            ),
            ("Black Spring Lookout", "Big Horn", 45.6449894, -106.7900373)
        );
        assert_eq!(first.raw["ELEV_IN_M"], "1125");
        assert!(
            first.observer_height_m.is_none()
                && first.operational_status.is_none()
                && first.structure_status.is_none()
        );
        let porcupine = report
            .diagnostics
            .iter()
            .find(|d| d.code == "duplicate_name")
            .unwrap();
        assert_eq!(porcupine.source_keys, ["775375", "775376"]);
        assert_eq!(
            report.records.iter().filter(|r| r.historical_name).count(),
            3
        );
        if let Some(path) = std::env::var_os("CARTO_GNIS_MONTANA_ARCHIVE") {
            let bytes = std::fs::read(path).unwrap();
            assert_eq!(format!("{:x}", Sha256::digest(&bytes)), SOURCE_HASH);
            assert_eq!(&extract(&bytes).unwrap(), archive);
        }
    }

    fn row(key: &str, name: &str, lat: &str, lon: &str) -> String {
        let mut columns: Vec<_> = bundled_extract().rows[0]
            .text
            .trim_end()
            .split('|')
            .collect();
        columns[0] = key;
        columns[1] = name;
        columns[9] = lat;
        columns[10] = lon;
        columns.join("|") + "\r\n"
    }
    #[test]
    fn lookout_candidates_retain_diagnostics_across_reorder() {
        let mut lines = vec![
            row("1", "Élan Lookout", "46", "-112"),
            row("2", "Élan Lookout", "46", "-112"),
            row("3", "Missing Lookout", "", "-112"),
            row("4", "Infinite Lookout", "NaN", "-112"),
            row("5", "Swapped Lookout", "-112", "46"),
            row("6", "Distant Lookout", "46", "-300"),
            row("7", "Unknown Lookout", "broken", "-112"),
            row("8", "North Lookout", "60", "-112"),
            row("9", "One Lookout", "47", "-111"),
            row("9", "Two Lookout", "48", "-113"),
            row("bad", "Bad Key Lookout", "46", "-112"),
            row("10", "Lookout Ski Area", "46", "-112"),
        ];
        let parse = |rows: &[String]| {
            extract((HEADER.to_owned() + "\n" + &rows.concat()).as_bytes())
                .unwrap()
                .inspect()
                .unwrap()
        };
        let a = parse(&lines);
        assert_eq!(
            (a.selected_rows, a.accepted_rows, a.rejected_rows),
            (11, 2, 9)
        );
        let codes = a
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect::<BTreeSet<_>>();
        for expected in [
            "duplicate_name",
            "duplicate_coordinates",
            "missing_coordinates",
            "invalid_coordinates",
            "swapped_coordinates",
            "coordinates_out_of_range",
            "outside_montana_envelope",
            "duplicate_id",
            "invalid_key",
        ] {
            assert!(codes.contains(expected), "{codes:?}");
        }
        assert_eq!(a.records[0].raw["FEATURE_NAME"], "Élan Lookout");
        lines.reverse();
        let b = parse(&lines);
        assert_eq!(
            a.records
                .iter()
                .map(|r| (&r.site_id, &r.raw))
                .collect::<Vec<_>>(),
            b.records
                .iter()
                .map(|r| (&r.site_id, &r.raw))
                .collect::<Vec<_>>()
        );
        assert_ne!(a.records[0].source_row, b.records[0].source_row);
        assert_ne!(a.extract_sha256, b.extract_sha256);
        for bad in [b"changed|columns\n".as_slice(), b"".as_slice(), &[0xff]] {
            assert!(extract(bad).is_err());
        }
        let source = HEADER.to_owned() + "\n" + &lines.concat();
        assert!(extract(source.trim_end().as_bytes()).is_err());
        assert!(extract((source + "too|few\n").as_bytes()).is_err());
    }
}
