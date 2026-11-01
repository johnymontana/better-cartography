//! The M5 seed fixture pack, `testdata/m5` (#839, #365 task 4), and its
//! manifest. `scripts/m5-fixtures.py` generates both; the expected result of
//! each fixture is a literal in that script, never read back from the
//! output, so a test that compares with [`Fixture::expected`] compares with
//! what the fixture was designed to hold.
//!
//! [`read`] verifies a fixture's size and sha256 against the manifest before
//! returning it. [`input`] is how a test reaches a fetched (uncommitted)
//! input: it skips with a printed reason when the input is absent, and fails
//! when it is present with other bytes. [`recipe_qualification`] reports a
//! recipe whose steps name capability rows that are not implemented yet as
//! unqualified, with the rows; it never passes.
//!
//! [`capability_conformance`] holds the M5 rows of the capability manifest
//! (`schemas/capabilities.json`, #365's operation matrix) to their
//! conformance tests.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::tolerance::Tolerance;

/// Name of the pack in `manifest.json`.
pub const PACK: &str = "m5-fixture-pack";
/// The pack version this module reads.
pub const PACK_VERSION: u32 = 1;
/// The pack must stay this small (bytes, all files).
pub const SIZE_CAP: u64 = 64 * 1024;
/// The generator named in the manifest.
pub const GENERATOR: &str = "scripts/m5-fixtures.py";
/// Set to `1` to make an absent fetched input a failure instead of a skip.
pub const REQUIRE_ENV: &str = "CARTO_REQUIRE_M5_FIXTURES";
/// Fixture kinds; a fixture id starts with its kind (`page.blank-a4`).
pub const KINDS: [&str; 3] = ["page", "geometry", "recipe"];
/// Capability-manifest domains whose rows [`capability_conformance`] checks.
pub const M5_DOMAINS: [&str; 2] = ["page", "art"];

/// The manifest's key for a frozen tolerance.
pub const fn manifest_key(tolerance: Tolerance) -> &'static str {
    match tolerance {
        Tolerance::GeometryAnalytic => "geometry_analytic",
        Tolerance::GeometryDerived => "geometry_derived",
        Tolerance::ColorDeltaE2000 => "color_delta_e2000",
        Tolerance::RasterDssim => "raster_dssim",
        Tolerance::HardEdgeAlpha => "hard_edge_alpha",
        Tolerance::TextPosition => "text_position",
        Tolerance::EffectExtent => "effect_extent",
    }
}

/// The repository root.
pub fn repo_dir() -> PathBuf {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    repo.canonicalize().unwrap_or(repo)
}

/// `<repo>/testdata/m5`.
pub fn pack_dir() -> PathBuf {
    repo_dir().join("testdata/m5")
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub pack: String,
    pub pack_version: u32,
    pub generator: String,
    pub licence: String,
    pub corpus: String,
    pub tolerances: BTreeMap<String, ToleranceEntry>,
    pub fixtures: BTreeMap<String, Fixture>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToleranceEntry {
    pub bound: f64,
    pub unit: String,
    pub method: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    /// Pack-relative path of the committed bytes.
    pub path: String,
    /// One of [`KINDS`].
    pub kind: String,
    /// How the generator makes it (the generating function and its values).
    pub recipe: String,
    pub licence: String,
    pub bytes: u64,
    pub sha256: String,
    /// Fetched inputs the fixture needs, pinned by sha256.
    pub inputs: Vec<Input>,
    /// The expected result, as the generator's SPEC states it.
    pub expected: Value,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// Repository-relative path.
    pub path: String,
    pub sha256: String,
    /// What puts it there (`testdata/fetch.sh`).
    pub fetched_by: String,
}

/// The committed manifest. Panics if it is missing or does not parse.
pub fn manifest() -> Manifest {
    let path = pack_dir().join("manifest.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Everything wrong with `manifest` against the pack in `dir`: identity,
/// the frozen tolerances, each fixture's id, kind, recipe, licence, inputs,
/// size and sha256, files on disk the manifest does not list, and the size
/// cap. Empty when the pack is valid.
pub fn validate(manifest: &Manifest, dir: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    if manifest.pack != PACK || manifest.pack_version != PACK_VERSION {
        problems.push(format!(
            "pack {}@{}, expected {PACK}@{PACK_VERSION}",
            manifest.pack, manifest.pack_version
        ));
    }
    if manifest.generator != GENERATOR {
        problems.push(format!("generator {}", manifest.generator));
    }
    let frozen: BTreeSet<&str> = Tolerance::ALL.iter().map(|t| manifest_key(*t)).collect();
    let listed: BTreeSet<&str> = manifest.tolerances.keys().map(String::as_str).collect();
    if frozen != listed {
        problems.push(format!(
            "tolerances {listed:?}, expected the frozen {frozen:?}"
        ));
    }
    for tolerance in Tolerance::ALL {
        if let Some(entry) = manifest.tolerances.get(manifest_key(tolerance))
            && (entry.bound != tolerance.bound() || entry.unit != tolerance.unit())
        {
            problems.push(format!(
                "tolerance {}: {} {} in the manifest, frozen at {} {}",
                manifest_key(tolerance),
                entry.bound,
                entry.unit,
                tolerance.bound(),
                tolerance.unit()
            ));
        }
    }
    let mut total = 0u64;
    let mut paths = BTreeSet::new();
    for (id, fixture) in &manifest.fixtures {
        let kind_ok = KINDS.contains(&fixture.kind.as_str());
        if !kind_ok || id.split('.').next() != Some(fixture.kind.as_str()) {
            problems.push(format!("{id}: kind {:?}", fixture.kind));
        }
        if fixture.recipe.trim().is_empty() || fixture.licence.trim().is_empty() {
            problems.push(format!("{id}: no recipe or licence"));
        }
        if !paths.insert(fixture.path.clone()) {
            problems.push(format!("{id}: {} is listed twice", fixture.path));
        }
        if let Some(t) = fixture.expected.get("tolerance").and_then(Value::as_str)
            && !manifest.tolerances.contains_key(t)
        {
            problems.push(format!("{id}: unknown tolerance {t}"));
        }
        if !fixture.expected.is_object()
            || fixture.expected.as_object().is_some_and(|o| o.is_empty())
        {
            problems.push(format!("{id}: no expected result"));
        }
        for input in &fixture.inputs {
            if !is_sha256(&input.sha256) || input.fetched_by.trim().is_empty() {
                problems.push(format!("{id}: input {} is not pinned", input.path));
            }
            if !input.path.starts_with("testdata/") || input.path.starts_with("testdata/m5/") {
                problems.push(format!(
                    "{id}: input {} is not a fetched testdata path",
                    input.path
                ));
            }
        }
        match std::fs::read(dir.join(&fixture.path)) {
            Ok(bytes) => {
                total += bytes.len() as u64;
                let digest = sha256_hex(&bytes);
                if bytes.len() as u64 != fixture.bytes || digest != fixture.sha256 {
                    problems.push(format!(
                        "{id}: {} is {} bytes, sha256 {digest}; the manifest says {} bytes, \
                         sha256 {}",
                        fixture.path,
                        bytes.len(),
                        fixture.bytes,
                        fixture.sha256
                    ));
                }
            }
            Err(e) => problems.push(format!("{id}: reading {}: {e}", fixture.path)),
        }
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            problems.push(format!("cannot list {}", at.display()));
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = path
                .strip_prefix(dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            if name == "manifest.json" || name == "README.md" {
                total += entry.metadata().map(|m| m.len()).unwrap_or(0);
            } else if !paths.contains(&name) {
                problems.push(format!("{name} is not in the manifest"));
            }
        }
    }
    if total >= SIZE_CAP {
        problems.push(format!("the pack is {total} bytes, over {SIZE_CAP}"));
    }
    problems
}

/// The fixture `id` and its committed bytes, after checking their size and
/// sha256 against the manifest. Panics on any difference.
pub fn read(id: &str) -> (Fixture, Vec<u8>) {
    let manifest = manifest();
    let fixture = manifest
        .fixtures
        .get(id)
        .unwrap_or_else(|| panic!("{id} is not in the M5 fixture manifest"))
        .clone();
    let path = pack_dir().join(&fixture.path);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let digest = sha256_hex(&bytes);
    assert!(
        bytes.len() as u64 == fixture.bytes && digest == fixture.sha256,
        "{id} does not match the manifest ({} bytes, sha256 {digest}; expected {} bytes, sha256 \
         {}). Fixtures are regenerated only by scripts/m5-fixtures.py --write, with their SPEC \
         reviewed.",
        bytes.len(),
        fixture.bytes,
        fixture.sha256
    );
    (fixture, bytes)
}

/// What [`check_input`] found.
#[derive(Clone, Debug, PartialEq)]
pub enum InputState {
    /// Present with the pinned bytes.
    Verified(PathBuf),
    /// Absent; the test skips with this reason.
    Absent(String),
}

/// Whether the fetched input at `path` (repository-relative) is present
/// with the bytes `sha256` pins. A present file with other bytes is an
/// error: a stale or edited input must not stand in for the pinned one.
pub fn check_input(
    repo: &Path,
    path: &str,
    sha256: &str,
    fetched_by: &str,
) -> Result<InputState, String> {
    let full = repo.join(path);
    match std::fs::read(&full) {
        Ok(bytes) => {
            let digest = sha256_hex(&bytes);
            if digest == sha256 {
                Ok(InputState::Verified(full))
            } else {
                Err(format!(
                    "{path} is present but is not the pinned input (sha256 {digest}, expected \
                     {sha256}); delete it and rerun {fetched_by}"
                ))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(InputState::Absent(format!(
            "{path} is not fetched; run {fetched_by}"
        ))),
        Err(e) => Err(format!("reading {}: {e}", full.display())),
    }
}

fn required() -> bool {
    std::env::var(REQUIRE_ENV).is_ok_and(|v| v.trim() == "1")
}

/// The path of fetched input `input` for `test`, or `None` after printing
/// `skipped <test>: <reason>` when it is absent (the AGENTS rule for fetched
/// fixtures). Panics when it is present with other bytes, and when it is
/// absent while `CARTO_REQUIRE_M5_FIXTURES=1`.
#[track_caller]
pub fn input(test: &str, input: &Input) -> Option<PathBuf> {
    match check_input(&repo_dir(), &input.path, &input.sha256, &input.fetched_by) {
        Ok(InputState::Verified(path)) => Some(path),
        Ok(InputState::Absent(reason)) => {
            assert!(!required(), "{test}: {reason} ({REQUIRE_ENV}=1)");
            eprintln!("skipped {test}: {reason}");
            None
        }
        Err(problem) => panic!("{test}: {problem}"),
    }
}

/// Whether a recipe can be evaluated yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Qualification {
    /// Every step names an implemented capability row.
    Ready,
    /// Some steps name rows that are not implemented (or not in the
    /// manifest); the recipe reports unqualified, never a pass.
    Unqualified { missing: Vec<String> },
}

/// The [`Qualification`] of a recipe document (`{"steps": [{"op": …}]}`),
/// given which capability rows are implemented.
pub fn recipe_qualification(
    recipe: &Value,
    implemented: impl Fn(&str) -> bool,
) -> Result<Qualification, String> {
    let steps = recipe
        .get("steps")
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
        .ok_or("a recipe needs a non-empty steps array")?;
    let mut missing = BTreeSet::new();
    for (i, step) in steps.iter().enumerate() {
        let op = step
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("step {i} has no op"))?;
        if !implemented(op) {
            missing.insert(op.to_string());
        }
    }
    Ok(if missing.is_empty() {
        Qualification::Ready
    } else {
        Qualification::Unqualified {
            missing: missing.into_iter().collect(),
        }
    })
}

/// The committed capability manifest, `schemas/capabilities.json`.
pub fn capability_manifest() -> Value {
    let path = repo_dir().join("schemas/capabilities.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()))
}

/// Ids of the rows of `capabilities` whose availability is `implemented`.
pub fn implemented_rows(capabilities: &Value) -> BTreeSet<String> {
    capabilities["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["availability"]["state"] == "implemented")
        .filter_map(|row| row["id"].as_str().map(str::to_string))
        .collect()
}

/// Every `#[test] fn NAME` in the `.rs` files under `dir` (skipping
/// `target`), with the text that follows it up to the next `#[test]`.
pub fn rust_tests(dir: &Path) -> BTreeMap<String, String> {
    let mut tests = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "target" {
                    stack.push(path);
                }
                continue;
            }
            if !name.ends_with(".rs") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for chunk in text.split("#[test]").skip(1) {
                let Some(at) = chunk.find("fn ") else {
                    continue;
                };
                let rest = &chunk[at + 3..];
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                if end > 0 {
                    tests.insert(rest[..end].to_string(), chunk.to_string());
                }
            }
        }
    }
    tests
}

/// What [`capability_conformance`] checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConformanceCheck {
    /// The M5 rows found, by id.
    pub rows: Vec<String>,
    /// What is wrong with them.
    pub problems: Vec<String>,
}

/// Every row of `capabilities` in one of [`M5_DOMAINS`] that is callable
/// cites at least one test and every cited test exists in `tests`. An
/// `implemented` row also needs one cited test that names the row's id as a
/// string literal (`"page.tree.add"`), which is how a conformance test
/// reaches the row through `invoke`; a `host-only` row runs in the app, so
/// citing an existing test is enough. Pending and unavailable rows are
/// listed but need no tests yet. No rows is not a problem: the check starts
/// to enforce when the first M5 row lands (#837).
pub fn capability_conformance(
    capabilities: &Value,
    tests: &BTreeMap<String, String>,
) -> ConformanceCheck {
    let mut check = ConformanceCheck::default();
    let Some(rows) = capabilities["operations"].as_array() else {
        check.problems.push("no operations array".into());
        return check;
    };
    for row in rows {
        let Some(id) = row["id"].as_str() else {
            check.problems.push("a row without an id".into());
            continue;
        };
        let domain = id.split('.').next().unwrap_or("");
        if !M5_DOMAINS.contains(&domain) {
            continue;
        }
        check.rows.push(id.to_string());
        let state = row["availability"]["state"].as_str().unwrap_or("");
        if !matches!(state, "implemented" | "host-only") {
            continue;
        }
        let cited: Vec<&str> = row["tests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if cited.is_empty() {
            check
                .problems
                .push(format!("{id}: {state} without conformance tests"));
            continue;
        }
        let literal = format!("\"{id}\"");
        let mut exercised = false;
        for test in &cited {
            match tests.get(*test) {
                Some(body) => exercised |= body.contains(&literal),
                None => check
                    .problems
                    .push(format!("{id}: cites {test}, which is not a test")),
            }
        }
        if state == "implemented" && !exercised {
            check.problems.push(format!(
                "{id}: none of its tests ({}) names {literal}; a conformance test calls the row",
                cited.join(", ")
            ));
        }
    }
    check
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tolerance::{self, Geometry};
    use serde_json::json;

    #[test]
    fn m5_committed_pack_validates() {
        let manifest = manifest();
        let problems = validate(&manifest, &pack_dir());
        assert!(problems.is_empty(), "testdata/m5: {problems:#?}");
        assert_eq!(manifest.licence, "CC0-1.0 (synthetic)");
        assert!(manifest.corpus.contains("D-3"), "{}", manifest.corpus);
        let ids: Vec<&str> = manifest.fixtures.keys().map(String::as_str).collect();
        assert_eq!(
            ids,
            [
                "geometry.analytic-shapes",
                "page.blank-a4",
                "page.font-substitution-a4",
                "page.malformed-duplicate-art-id",
                "page.malformed-negative-size",
                "page.malformed-truncated",
                "page.malformed-unknown-kind",
                "page.paths-a4",
                "page.text-a4",
                "page.text-frames-a4",
                "recipe.two-frame-a2",
                "recipe.two-page-a2-a4",
            ]
        );
        for fixture in manifest.fixtures.values() {
            assert_eq!(fixture.licence, manifest.licence);
        }
    }

    #[test]
    fn m5_manifest_tolerances_are_the_frozen_ones() {
        let manifest = manifest();
        for t in Tolerance::ALL {
            let entry = &manifest.tolerances[manifest_key(t)];
            assert_eq!((entry.bound, entry.unit.as_str()), (t.bound(), t.unit()));
            assert!(!entry.method.is_empty());
        }
    }

    #[test]
    fn m5_validate_reports_each_defect() {
        let dir = tempfile::tempdir().unwrap();
        let good = manifest();
        for fixture in good.fixtures.values() {
            let to = dir.path().join(&fixture.path);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(pack_dir().join(&fixture.path), to).unwrap();
        }
        assert_eq!(validate(&good, dir.path()), Vec::<String>::new());

        let mut loosened = good.clone();
        loosened
            .tolerances
            .get_mut("geometry_analytic")
            .unwrap()
            .bound = 0.02;
        let problems = validate(&loosened, dir.path());
        assert!(
            problems
                .iter()
                .any(|p| p.contains("geometry_analytic") && p.contains("frozen at 0.01")),
            "{problems:?}"
        );

        let blank = dir.path().join("pages/blank-a4.json");
        let mut edited = std::fs::read(&blank).unwrap();
        edited.push(b' ');
        std::fs::write(&blank, edited).unwrap();
        std::fs::write(dir.path().join("pages/extra.json"), "{}").unwrap();
        let mut bad_input = good.clone();
        bad_input
            .fixtures
            .get_mut("recipe.two-frame-a2")
            .unwrap()
            .inputs[0]
            .sha256 = "abc".into();
        let problems = validate(&bad_input, dir.path());
        assert!(
            problems
                .iter()
                .any(|p| p.starts_with("page.blank-a4:") && p.contains("the manifest says")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p == "pages/extra.json is not in the manifest"),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("is not pinned")),
            "{problems:?}"
        );
    }

    #[test]
    fn m5_read_checks_the_hash() {
        let (fixture, bytes) = read("page.blank-a4");
        assert_eq!(fixture.kind, "page");
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(page["items"], json!([]));
        let result = std::panic::catch_unwind(|| read("page.missing"));
        assert!(result.is_err());
    }

    /// The blank A4 page is the analytic ISO size, by the frozen tolerance.
    #[test]
    fn m5_blank_a4_is_iso_a4() {
        let (fixture, bytes) = read("page.blank-a4");
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        let size: [f64; 2] = serde_json::from_value(page["size_pt"].clone()).unwrap();
        let mm = 72.0 / 25.4;
        tolerance::points(&[[210.0 * mm, 297.0 * mm]], &[size], Geometry::Analytic)
            .assert("A4 in points");
        assert_eq!(page["size_pt"], fixture.expected["size_pt"]);
    }

    /// The malformed pages carry exactly the defect the manifest names, at
    /// its JSON pointer.
    #[test]
    fn m5_malformed_pages_carry_their_defect() {
        let manifest = manifest();
        let mut seen = 0;
        for (id, fixture) in &manifest.fixtures {
            if fixture.expected["outcome"] != "refused" {
                continue;
            }
            seen += 1;
            let (_, bytes) = read(id);
            let defect = fixture.expected["defect"].as_str().unwrap();
            if defect == "invalid_json" {
                assert!(serde_json::from_slice::<Value>(&bytes).is_err(), "{id}");
                continue;
            }
            let page: Value = serde_json::from_slice(&bytes).unwrap();
            let pointer = fixture.expected["pointer"].as_str().unwrap();
            let at = page
                .pointer(pointer)
                .unwrap_or_else(|| panic!("{id}: nothing at {pointer}"));
            match defect {
                "non_positive_size" => assert!(at.as_f64().unwrap() <= 0.0, "{id}"),
                "duplicate_art_id" => {
                    assert_eq!(at, &fixture.expected["art_id"], "{id}");
                    assert_eq!(page.pointer("/items/0/id"), Some(at), "{id}");
                }
                "unknown_art_kind" => assert_eq!(at, &fixture.expected["value"], "{id}"),
                other => panic!("{id}: unknown defect {other}"),
            }
        }
        assert_eq!(seen, 4);
    }

    type Segment = [[f64; 2]; 4];

    /// Cubic segments (lines as degenerate cubics) of one subpath.
    fn segments(subpath: &Value) -> Vec<Segment> {
        let (mut out, mut start, mut at) = (Vec::new(), [0.0; 2], [0.0; 2]);
        for command in subpath.as_array().unwrap() {
            let c = command.as_array().unwrap();
            let v: Vec<f64> = c[1..].iter().map(|n| n.as_f64().unwrap()).collect();
            match c[0].as_str().unwrap() {
                "M" => (start, at) = ([v[0], v[1]], [v[0], v[1]]),
                "L" => {
                    out.push([at, at, [v[0], v[1]], [v[0], v[1]]]);
                    at = [v[0], v[1]];
                }
                "C" => {
                    out.push([at, [v[0], v[1]], [v[2], v[3]], [v[4], v[5]]]);
                    at = [v[4], v[5]];
                }
                "Z" => {
                    if at != start {
                        out.push([at, at, start, start]);
                    }
                    at = start;
                }
                other => panic!("unknown command {other}"),
            }
        }
        out
    }

    fn point_at(s: &Segment, t: f64) -> [f64; 2] {
        let m = 1.0 - t;
        let w = [m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t];
        [0, 1].map(|c| (0..4).map(|j| w[j] * s[j][c]).sum())
    }

    /// Dense samples of a subpath; their extremes, chord lengths and
    /// shoelace area converge on the analytic values.
    fn samples(subpath: &Value, per_segment: usize) -> Vec<[f64; 2]> {
        let mut out = Vec::new();
        for s in segments(subpath) {
            for i in 0..per_segment {
                out.push(point_at(&s, i as f64 / per_segment as f64));
            }
        }
        out
    }

    fn sampled_bounds(points: &[[f64; 2]]) -> [f64; 4] {
        points.iter().fold(
            [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
            |[a, b, c, d], [x, y]| [a.min(*x), b.min(*y), c.max(*x), d.max(*y)],
        )
    }

    fn shoelace(points: &[[f64; 2]]) -> f64 {
        let n = points.len();
        (0..n)
            .map(|i| {
                let (p, q) = (points[i], points[(i + 1) % n]);
                p[0] * q[1] - q[0] * p[1]
            })
            .sum::<f64>()
            / 2.0
    }

    fn polyline_length(points: &[[f64; 2]], closed: bool) -> f64 {
        let n = points.len();
        let edges = if closed { n } else { n - 1 };
        (0..edges)
            .map(|i| {
                let (p, q) = (points[i], points[(i + 1) % n]);
                (q[0] - p[0]).hypot(q[1] - p[1])
            })
            .sum()
    }

    /// The filled area of an outer outline with holes nested directly in
    /// it (the fixtures' only arrangement), from signed subpath areas: a
    /// hole is subtracted when the winding inside it does not fill.
    fn nested_area(signed: &[f64], rule: &str) -> f64 {
        let outer = signed[0];
        let mut total = outer.abs();
        for inner in &signed[1..] {
            let winding = outer.signum() as i32 + inner.signum() as i32;
            let fills = match rule {
                "nonzero" => winding != 0,
                _ => winding % 2 != 0,
            };
            if !fills {
                total -= inner.abs();
            }
        }
        total
    }

    /// The analytic shapes, recomputed independently in Rust, meet their
    /// manifest values within the frozen analytic tolerance; the four-cubic
    /// circle against the true circle needs the derived one.
    #[test]
    fn m5_analytic_shapes_meet_the_frozen_tolerance() {
        let (fixture, bytes) = read("geometry.analytic-shapes");
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        let expected = &fixture.expected["shapes"];
        for shape in doc["shapes"].as_array().unwrap() {
            let id = shape["id"].as_str().unwrap();
            let want = &expected[id];
            let subpaths = shape["subpaths"].as_array().unwrap();
            let closed = subpaths
                .iter()
                .all(|sp| sp.as_array().unwrap().last() == Some(&json!(["Z"])));
            let sampled: Vec<Vec<[f64; 2]>> = subpaths.iter().map(|sp| samples(sp, 4096)).collect();
            let mut all: Vec<[f64; 2]> = sampled.iter().flatten().copied().collect();
            if !closed {
                // An open curve ends at its last point, not at t = 1 − 1/n.
                let last = segments(&subpaths[0]).last().unwrap()[3];
                all.push(last);
            }
            let bounds: [f64; 4] = serde_json::from_value(want["bounds_pt"].clone()).unwrap();
            tolerance::bounds(bounds, sampled_bounds(&all), Geometry::Analytic)
                .assert(&format!("{id} bounds"));
            let length: f64 = sampled
                .iter()
                .map(|pts| {
                    let mut pts = pts.clone();
                    if !closed {
                        pts.push(*all.last().unwrap());
                    }
                    polyline_length(&pts, closed)
                })
                .sum();
            tolerance::length(
                want["length_pt"].as_f64().unwrap(),
                length,
                Geometry::Analytic,
            )
            .assert(&format!("{id} length"));
            if let Some(area) = want["area_pt2"].as_f64() {
                let signed: Vec<f64> = sampled.iter().map(|pts| shoelace(pts)).collect();
                let rule = shape["fill_rule"].as_str().unwrap();
                tolerance::area(area, nested_area(&signed, rule), length, Geometry::Analytic)
                    .assert(&format!("{id} area"));
                if let Some(nz) = want["area_pt2_nonzero"].as_f64() {
                    let actual = nested_area(&signed, "nonzero");
                    tolerance::area(nz, actual, length, Geometry::Analytic)
                        .assert(&format!("{id} nonzero area"));
                }
            }
            if let Some(circle) = want.get("true_circle") {
                let c: [f64; 2] = serde_json::from_value(circle["center_pt"].clone()).unwrap();
                let r = circle["radius_pt"].as_f64().unwrap();
                let radial = |p: [f64; 2]| (p[0] - c[0]).hypot(p[1] - c[1]) - r;
                let analytic = tolerance::distance_to(&all, radial, Geometry::Analytic);
                assert!(!analytic.passed(), "{analytic}");
                let deviation = circle["max_radial_deviation_pt"].as_f64().unwrap();
                assert!((analytic.measurements[0].measured - deviation).abs() < 1e-5);
                tolerance::distance_to(&all, radial, Geometry::Derived)
                    .assert(&format!("{id} against the true circle"));
            }
        }
    }

    #[test]
    fn m5_recipe_inputs_match_the_natural_earth_pin() {
        let (fixture, bytes) = read("recipe.two-frame-a2");
        let recipe: Value = serde_json::from_slice(&bytes).unwrap();
        let record =
            std::fs::read_to_string(repo_dir().join("testdata/natural-earth.sha256")).unwrap();
        assert_eq!(fixture.inputs.len(), 1);
        for input in &fixture.inputs {
            let file = input.path.rsplit('/').next().unwrap();
            let line = format!("{}  {file}", input.sha256);
            assert!(record.lines().any(|l| l == line), "{line} is not pinned");
            assert_eq!(
                recipe["inputs"]["countries"]["sha256"],
                input.sha256.as_str()
            );
        }
        // The fetched input itself: verified when present, a skip otherwise.
        if let Some(path) = input(
            "m5_recipe_inputs_match_the_natural_earth_pin",
            &fixture.inputs[0],
        ) {
            assert!(path.ends_with("ne_110m_admin_0_countries.geojson"));
        }
    }

    #[test]
    fn m5_absent_inputs_skip_and_stale_inputs_fail() {
        let repo = tempfile::tempdir().unwrap();
        let data = b"fixture bytes";
        let pin = sha256_hex(data);
        let absent =
            check_input(repo.path(), "testdata/x/a.bin", &pin, "testdata/fetch.sh").unwrap();
        assert_eq!(
            absent,
            InputState::Absent("testdata/x/a.bin is not fetched; run testdata/fetch.sh".into())
        );
        std::fs::create_dir_all(repo.path().join("testdata/x")).unwrap();
        std::fs::write(repo.path().join("testdata/x/a.bin"), data).unwrap();
        assert!(matches!(
            check_input(repo.path(), "testdata/x/a.bin", &pin, "testdata/fetch.sh"),
            Ok(InputState::Verified(_))
        ));
        std::fs::write(repo.path().join("testdata/x/a.bin"), b"edited").unwrap();
        let stale =
            check_input(repo.path(), "testdata/x/a.bin", &pin, "testdata/fetch.sh").unwrap_err();
        assert!(
            stale.contains("not the pinned input") && stale.contains(&pin),
            "{stale}"
        );
        // An absent input never passes silently: `input` prints the reason
        // and returns None (or fails under CARTO_REQUIRE_M5_FIXTURES=1).
        if !required() {
            let missing = Input {
                path: "testdata/m5-absent/never-fetched.bin".into(),
                sha256: pin.clone(),
                fetched_by: "testdata/fetch.sh --m5".into(),
            };
            assert_eq!(
                input("m5_absent_inputs_skip_and_stale_inputs_fail", &missing),
                None
            );
        }
    }

    #[test]
    fn m5_recipe_is_unqualified_until_its_rows_exist() {
        let (_, bytes) = read("recipe.two-frame-a2");
        let recipe: Value = serde_json::from_slice(&bytes).unwrap();
        let ops: BTreeSet<String> = recipe["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["op"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            recipe_qualification(&recipe, |op| ops.contains(op)),
            Ok(Qualification::Ready)
        );
        assert_eq!(
            recipe_qualification(&recipe, |op| op != "art.frame.create"),
            Ok(Qualification::Unqualified {
                missing: vec!["art.frame.create".into()]
            })
        );
        assert!(recipe_qualification(&json!({"steps": []}), |_| true).is_err());
        // Against the committed manifest: unqualified exactly for the steps
        // whose rows are not implemented yet.
        let implemented = implemented_rows(&capability_manifest());
        let missing: Vec<String> = ops
            .iter()
            .filter(|op| !implemented.contains(*op))
            .cloned()
            .collect();
        let qualification = recipe_qualification(&recipe, |op| implemented.contains(op)).unwrap();
        if missing.is_empty() {
            assert_eq!(qualification, Qualification::Ready);
        } else {
            eprintln!("recipe.two-frame-a2 unqualified: {missing:?} not implemented");
            assert_eq!(qualification, Qualification::Unqualified { missing });
        }
    }

    fn row(id: &str, state: &str, tests: &[&str]) -> Value {
        json!({"id": id, "availability": {"state": state}, "tests": tests})
    }

    #[test]
    fn m5_conformance_check_passes_and_fails() {
        let tests: BTreeMap<String, String> = [
            (
                "page_add_matches_session",
                r#"() { invoke("page.tree.add", ...) }"#,
            ),
            ("page_unrelated", "() { assert!(true) }"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let none = json!({"operations": [row("layer.tree.list", "implemented", &[])]});
        assert_eq!(
            capability_conformance(&none, &tests),
            ConformanceCheck::default()
        );
        let good = json!({"operations": [
            row("page.tree.add", "implemented", &["page_add_matches_session", "page_unrelated"]),
            row("art.frame.create", "pending-adapter", &[]),
        ]});
        let check = capability_conformance(&good, &tests);
        assert_eq!(check.rows, ["page.tree.add", "art.frame.create"]);
        assert!(check.problems.is_empty(), "{:?}", check.problems);
        let bad = json!({"operations": [
            row("page.tree.add", "implemented", &[]),
            row("page.tree.list", "implemented", &["page_unrelated"]),
            row("art.rect.add", "host-only", &["no_such_test"]),
            row("art.canvas.render", "host-only", &[]),
        ]});
        let problems = capability_conformance(&bad, &tests).problems;
        assert_eq!(problems.len(), 4, "{problems:#?}");
        assert!(problems[0].contains("page.tree.add: implemented without conformance tests"));
        assert!(problems[1].contains("names \"page.tree.list\""));
        assert_eq!(
            problems[2],
            "art.rect.add: cites no_such_test, which is not a test"
        );
        assert!(problems[3].contains("art.canvas.render: host-only without conformance tests"));
        // A host-only row runs in the app: an existing test is enough.
        let host =
            json!({"operations": [row("art.canvas.render", "host-only", &["page_unrelated"])]});
        assert!(capability_conformance(&host, &tests).problems.is_empty());
    }

    /// #365's operation matrix is `schemas/capabilities.json`: every
    /// callable `page.*` and `art.*` row cites a conformance test that calls
    /// it. Passes with no such rows; enforces from the first one (#837).
    #[test]
    fn m5_capability_rows_cite_conformance_tests() {
        let tests = rust_tests(&repo_dir().join("engine/crates"));
        assert!(
            tests.contains_key("m5_capability_rows_cite_conformance_tests"),
            "the test scan finds this test"
        );
        let check = capability_conformance(&capability_manifest(), &tests);
        assert!(
            check.problems.is_empty(),
            "M5 capability rows without conformance: {:#?}",
            check.problems
        );
        eprintln!(
            "M5 capability rows checked: {} ({})",
            check.rows.len(),
            if check.rows.is_empty() {
                "none yet".to_string()
            } else {
                check.rows.join(", ")
            }
        );
    }
}
