//! Typed insertions for the baker and verified, immutable map reads.
use crate::{container, pixels};
use anyhow::{Context, Result, ensure};
use carto_core::schema::published::{
    manifest::*,
    schema::{self, APPLICATION_ID, KNOWN_REQUIRES},
    tiles::TILE_PX,
};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// A writer lives for a single transaction. All payloads are checked again
/// through the read-only decoder before replacing the destination.
pub struct Writer<'a> {
    pub(crate) db: &'a Connection,
}
impl Writer<'_> {
    pub fn write(
        path: &Path,
        manifest: &Manifest,
        populate: impl FnOnce(&Writer<'_>) -> Result<()>,
    ) -> Result<()> {
        validate_manifest(manifest)?;
        let bytes = serde_json::to_vec(manifest)?;
        Self::write_bytes(path, manifest, &bytes, populate)
    }

    pub(crate) fn write_bytes(
        path: &Path,
        manifest: &Manifest,
        bytes: &[u8],
        populate: impl FnOnce(&Writer<'_>) -> Result<()>,
    ) -> Result<()> {
        container::write(
            path,
            APPLICATION_ID,
            schema::DDL,
            bytes,
            &manifest.integrity,
            |db| {
                if has_labels(manifest) {
                    db.execute_batch(schema::LABELS_DDL)?;
                }
                populate(&Writer { db })
            },
        )
    }

    pub fn tile(
        &self,
        plane: u32,
        level: u32,
        col: u32,
        row: u32,
        codec: u8,
        data: &[u8],
    ) -> Result<()> {
        self.db.execute(
            "INSERT INTO tiles(plane,level,col,row,codec,data) VALUES(?,?,?,?,?,?)",
            params![plane, level, col, row, codec, data],
        )?;
        Ok(())
    }
    pub fn grid(&self, pick: u32, level: u32, col: u32, row: u32, data: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT INTO grids VALUES(?,?,?,?,?)",
            params![pick, level, col, row, data],
        )?;
        Ok(())
    }
    pub fn lattice(&self, id: u32, data: &[u8]) -> Result<()> {
        self.db
            .execute("INSERT INTO lattices VALUES(?,?)", params![id, data])?;
        Ok(())
    }
    pub fn feature(
        &self,
        pick: u32,
        fid: u32,
        title: &str,
        anchor: [f64; 2],
        props: &Value,
    ) -> Result<()> {
        self.db.execute(
            "INSERT INTO features VALUES(?,?,?,?,?,?)",
            params![
                pick,
                fid,
                title,
                anchor[0],
                anchor[1],
                serde_json::to_string(props)?
            ],
        )?;
        Ok(())
    }
    pub fn label(
        &self,
        sheet: u32,
        level: u32,
        seq: u32,
        rect: [f64; 4],
        text: &str,
        feature: [u32; 2],
    ) -> Result<()> {
        self.db.execute(
            "INSERT INTO labels VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![
                sheet, level, seq, rect[0], rect[1], rect[2], rect[3], text, feature[0], feature[1]
            ],
        )?;
        Ok(())
    }
    pub fn asset(&self, name: &str, png: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT INTO assets VALUES(?,'image/png',?)",
            params![name, png],
        )?;
        Ok(())
    }
}

pub struct Reader {
    pub(crate) db: Connection,
    pub(crate) manifest: Manifest,
}

pub fn verify(path: &Path) -> Result<Manifest> {
    Ok(Reader::open(path)?.manifest)
}

fn has_labels(m: &Manifest) -> bool {
    m.integrity.tables.iter().any(|t| t.name == "labels")
}

impl Reader {
    /// The description checked against the digest and the decoded tables.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Check compatibility before decoding any feature-dependent structure.
    /// Never use data outside the verified projection for this version.
    pub fn open(path: &Path) -> Result<Self> {
        let db = container::open(path, APPLICATION_ID)?;
        let bytes = container::manifest(&db)?;
        #[derive(serde::Deserialize)]
        struct Version {
            format: Format,
            requires: Vec<String>,
            writer: Minimum,
        }
        #[derive(serde::Deserialize)]
        struct Minimum {
            min_reader: String,
        }
        let version: Version = serde_json::from_slice(&bytes)?;
        container::check_version(
            &version.format,
            &version.requires,
            KNOWN_REQUIRES,
            &version.writer.min_reader,
        )?;
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        validate_manifest(&manifest)?;
        let required = schema::integrity(has_labels(&manifest));
        container::verify_digest(&db, &bytes, &manifest.integrity, &required)?;
        let reader = Self { db, manifest };
        reader.verify_features()?;
        reader.verify_assets()?;
        reader.verify_spatial()?;
        reader.verify_pixels()?;
        Ok(reader)
    }

    fn verify_features(&self) -> Result<()> {
        let layers: HashMap<_, _> = self
            .manifest
            .sheets
            .iter()
            .flat_map(|s| s.pick.iter().map(move |p| (p.pick, (s, p))))
            .collect();
        let mut stmt = self
            .db
            .prepare("SELECT pick,fid,title,anchor_x,anchor_y,props FROM features")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (sheet, layer) = layers
                .get(&r.get::<_, u32>(0)?)
                .context("unknown feature layer")?;
            ensure!(r.get::<_, u32>(1)? > 0, "zero is reserved for no feature");
            let _title = r.get_ref(2)?.as_str()?;
            ensure!(
                inside(sheet, r.get(3)?, r.get(4)?),
                "feature anchor outside sheet"
            );
            let props = r.get_ref(5)?.as_str()?;
            ensure!(
                props.len() <= schema::MAX_PROPS,
                "feature properties exceed 64 KiB"
            );
            let values: serde_json::Map<String, Value> = serde_json::from_str(props)?;
            ensure!(
                values.iter().all(|(key, value)| layer
                    .fields
                    .iter()
                    .any(|field| &field.key == key)
                    && !value.is_array()
                    && !value.is_object()),
                "unlisted or compound attribute"
            );
        }
        if !has_labels(&self.manifest) {
            return Ok(());
        }
        let mut stmt = self
            .db
            .prepare("SELECT sheet,level,seq,x0,y0,x1,y1,text,pick,fid FROM labels")?;
        let mut rows = stmt.query([])?;
        let mut feature = self
            .db
            .prepare("SELECT 1 FROM features WHERE pick=?1 AND fid=?2")?;
        while let Some(r) = rows.next()? {
            let pick: u32 = r.get(8)?;
            let (s, _) = layers.get(&pick).context("unknown label layer")?;
            let level: u32 = r.get(1)?;
            let _: u32 = r.get(2)?;
            ensure!(
                s.id == r.get::<_, u32>(0)? && s.levels.iter().any(|l| l.level == level),
                "unknown label placement"
            );
            let (x0, y0, x1, y1) = (
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, f64>(5)?,
                r.get::<_, f64>(6)?,
            );
            ensure!(
                inside(s, x0, y0)
                    && inside(s, x1, y1)
                    && x1 > x0
                    && y1 > y0
                    && !r.get_ref(7)?.as_str()?.is_empty(),
                "invalid label box"
            );
            ensure!(
                feature.exists([pick, r.get::<_, u32>(9)?])?,
                "unknown label feature"
            );
        }
        Ok(())
    }

    fn verify_assets(&self) -> Result<()> {
        let mut swatches: HashSet<_> = self
            .manifest
            .legend
            .iter()
            .map(|entry| entry.swatch.as_str())
            .collect();
        let mut stmt = self.db.prepare("SELECT name,mime,data FROM assets")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let name = r.get_ref(0)?.as_str()?;
            let data = r.get_ref(2)?.as_blob()?;
            ensure!(
                r.get_ref(1)?.as_str()? == "image/png" && data.len() <= 4 << 20,
                "invalid image asset"
            );
            let swatch = swatches.remove(name);
            ensure!(swatch || name == "thumbnail.png", "unknown asset");
            pixels::verify_png(data, swatch.then_some([132, 84]))?;
        }
        ensure!(swatches.is_empty(), "missing legend swatch");
        Ok(())
    }
}

fn inside(sheet: &Sheet, x: f64, y: f64) -> bool {
    (0.0..=sheet.size[0]).contains(&x) && (0.0..=sheet.size[1]).contains(&y)
}

fn validate_manifest(m: &Manifest) -> Result<()> {
    ensure!(
        m.map.map_id == m.map.profile_id
            && !m.map.map_id.is_nil()
            && !m.map.document_id.is_nil()
            && !m.map.build_id.is_nil()
            && !m.map.title.trim().is_empty()
            && m.map.sequence > 0,
        "invalid map identity"
    );
    let hash = m
        .map
        .fingerprint
        .strip_prefix("sha256:")
        .context("map fingerprint")?;
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid map fingerprint"
    );
    chrono::DateTime::parse_from_rfc3339(&m.map.published_at)?;
    ensure!(
        m.tile_px == TILE_PX && m.color.bits == 8 && m.color.space == "srgb",
        "unsupported tile or color profile"
    );
    ensure!(
        (1..=64).contains(&m.sheets.len()) && m.groups.len() <= 16,
        "sheet or group limit"
    );
    let mut groups = HashSet::new();
    for g in &m.groups {
        ensure!(
            !g.id.is_empty() && groups.insert(&g.id),
            "duplicate or empty group"
        );
    }
    let group_ok = |id: &Option<String>| id.as_ref().is_none_or(|name| groups.contains(name));
    let mut sheet_ids = HashSet::new();
    let mut picks = HashSet::new();
    let mut planes = HashSet::new();
    for sheet in &m.sheets {
        ensure!(
            sheet.id > 0
                && sheet_ids.insert(sheet.id)
                && sheet.size.iter().all(|n| *n > 0.0 && n.is_finite())
                && sheet.unit == "pt",
            "invalid sheet"
        );
        ensure!(
            sheet.kind != SheetKind::View
                || sheet
                    .reference_scale
                    .is_some_and(|s| s.is_finite() && s > 0.0),
            "view needs a reference scale"
        );
        validate_levels(sheet)?;
        let mut frames = HashSet::new();
        for frame in &sheet.frames {
            ensure!(
                !frame.id.is_empty()
                    && frames.insert(&frame.id)
                    && frame.outline.len() >= 3
                    && frame.outline.iter().all(|[x, y]| inside(sheet, *x, *y)),
                "invalid frame outline or id"
            );
            if let Some(id) = frame.opens_sheet {
                ensure!(
                    sheet.kind == SheetKind::Page
                        && m.sheets
                            .iter()
                            .any(|s| s.id == id && s.kind == SheetKind::View),
                    "invalid companion view"
                );
            }
        }
        for pick in &sheet.pick {
            let mut keys = HashSet::new();
            ensure!(
                pick.pick > 0
                    && picks.insert(pick.pick)
                    && frames.contains(&pick.frame)
                    && group_ok(&pick.group)
                    && pick.grid_divisor > 0
                    && pick
                        .fields
                        .iter()
                        .all(|f| !f.key.is_empty() && keys.insert(&f.key))
                    && !pick.title_field.is_empty(),
                "invalid pick layer"
            );
        }
        ensure!(
            (1..=16).contains(&sheet.planes.len())
                && sheet.planes.iter().filter(|p| p.alpha).count() <= 8,
            "plane limit"
        );
        for p in &sheet.planes {
            ensure!(
                planes.insert(p.plane)
                    && p.alpha == (p.role != PlaneRole::Base)
                    && p.group.is_some() == (p.role == PlaneRole::Group)
                    && group_ok(&p.group),
                "invalid plane"
            );
        }
        validate_program(sheet)?;
    }
    for entry in &m.legend {
        ensure!(
            sheet_ids.contains(&entry.sheet)
                && group_ok(&entry.group)
                && entry.swatch.starts_with("legend/")
                && !entry.swatch.contains("..")
                && !entry.swatch.contains('\\'),
            "invalid legend entry"
        );
    }
    Ok(())
}

fn validate_levels(sheet: &Sheet) -> Result<()> {
    ensure!(
        (1..=24).contains(&sheet.levels.len())
            && sheet.max_upsample.is_finite()
            && sheet.max_upsample >= 1.0,
        "level limit or upsample"
    );
    let mut ids = HashSet::new();
    let mut built = 0;
    for level in &sheet.levels {
        let [w, h] = level.size_px;
        let d = level.px_per_unit;
        ensure!(
            ids.insert(level.level) && w > 0 && h > 0 && d.is_finite() && d > 0.0,
            "invalid level"
        );
        match sheet.kind {
            SheetKind::View => ensure!(
                w.max(h) <= 65536 && u64::from(w) * u64::from(h) <= 1_000_000_000,
                "view level exceeds export cap"
            ),
            SheetKind::Page => ensure!(w.max(h) <= 65535, "page level exceeds export cap"),
        }
        ensure!(
            level
                .size_px
                .into_iter()
                .zip(sheet.size)
                .all(|(px, n)| (f64::from(px) - n * d).abs() < 1.0),
            "level size disagrees with density"
        );
        if level.kind == LevelKind::Built {
            ensure!(
                level.design_scale.is_some_and(|n| n.is_finite() && n > 0.0),
                "built level needs a scale"
            );
            built += 1;
        }
    }
    ensure!(
        match sheet.level_choice {
            LevelChoice::Density => built == 1,
            LevelChoice::DesignFloor => sheet.kind == SheetKind::View && built >= 2,
        },
        "level choice and built scales disagree"
    );
    Ok(())
}

fn validate_program(sheet: &Sheet) -> Result<()> {
    let mut used = HashSet::new();
    let mut next = |id: u32| -> Result<&Plane> {
        ensure!(used.insert(id), "plane used twice");
        sheet
            .planes
            .iter()
            .find(|p| p.plane == id)
            .context("unknown compose plane")
    };
    let Some((ComposeStep::Plane { plane, group: None }, rest)) = sheet.compose.split_first()
    else {
        anyhow::bail!("missing opaque base")
    };
    ensure!(next(*plane)?.role == PlaneRole::Base, "expected base plane");
    let overlay = |plane: &Plane, group: &Option<String>| -> Result<()> {
        ensure!(
            matches!(plane.role, PlaneRole::Group | PlaneRole::AlwaysOn) && group == &plane.group,
            "incorrect plane condition"
        );
        Ok(())
    };
    for step in rest {
        match step {
            ComposeStep::Plane { plane, group } => overlay(next(*plane)?, group)?,
            ComposeStep::Frame { frame, mask, steps } => {
                ensure!(
                    !steps.is_empty()
                        && sheet.frames.iter().any(|f| &f.id == frame)
                        && next(*mask)?.role == PlaneRole::Mask,
                    "invalid frame mask"
                );
                for step in steps {
                    let ComposeStep::Plane { plane, group } = step else {
                        anyhow::bail!("nested frame")
                    };
                    overlay(next(*plane)?, group)?;
                }
            }
        }
    }
    ensure!(used.len() == sheet.planes.len(), "unreferenced plane");
    Ok(())
}
