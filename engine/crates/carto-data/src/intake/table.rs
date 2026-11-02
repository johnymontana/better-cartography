//! Materialize selected columns from the frozen source into a private GeoPackage.
//! A failed conversion or cancelled copy drops the candidate in full.
use super::{FrozenIntake, IntakeCrs, IntakeFormat, offline::Offline, open_dataset, problem};
use crate::DataError;
use gdal::{
    DriverManager,
    vector::{
        Defn, Feature, FieldDefn, Geometry, LayerAccess, LayerOptions, OGRFieldType,
        OGRwkbGeometryType, geometry_type_flatten, geometry_type_to_name,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TableSelection {
    pub member: String,
    pub layer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_policy: Option<carto_core::intake::TableReadPolicy>,
    /// Omitted keeps every supported attribute, in source order. An empty list imports only geometry.
    #[serde(default)]
    pub fields: Option<Vec<SelectedField>>,
    /// Only used for coordinates without a source declaration.
    #[serde(default)]
    pub missing_crs: Option<String>,
    #[serde(default)]
    pub geometry: GeometrySelection,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectedField {
    pub name: String,
    #[serde(default)]
    pub policy: FieldPolicy,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldPolicy {
    #[default]
    Preserve,
    Text,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum GeometrySelection {
    #[default]
    Declared,
    Xy {
        x: String,
        y: String,
    },
    AttributeTable,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TableMaterialization {
    pub member: String,
    pub layer: String,
    pub rows: u64,
    pub geometry: Option<String>,
    pub source_crs: Option<IntakeCrs>,
    pub fields: Vec<SelectedField>,
}

pub struct StagedIntakeTable {
    directory: TempDir,
    pub manifest: TableMaterialization,
}
impl StagedIntakeTable {
    pub fn path(&self) -> PathBuf {
        self.directory.path().join("selected.gpkg")
    }
}

pub(super) fn supported_type(ty: OGRFieldType::Type) -> bool {
    matches!(
        ty,
        OGRFieldType::OFTInteger
            | OGRFieldType::OFTInteger64
            | OGRFieldType::OFTReal
            | OGRFieldType::OFTString
            | OGRFieldType::OFTDate
    )
}

struct Column {
    source: Option<usize>,
    field: SelectedField,
    ty: OGRFieldType::Type,
}

fn columns(
    defn: &Defn,
    fid: Option<&str>,
    selection: Option<&[SelectedField]>,
) -> Result<Vec<Column>, DataError> {
    let source = defn.fields().collect::<Vec<_>>();
    if source.len() > 2048 {
        return Err(problem("Sublayer exceeds the field budget"));
    }
    let selected = selection.map_or_else(
        || {
            source
                .iter()
                .map(|field| SelectedField {
                    name: field.name(),
                    policy: FieldPolicy::Preserve,
                })
                .chain(fid.map(|n| SelectedField {
                    name: n.to_owned(),
                    policy: FieldPolicy::Preserve,
                }))
                .collect::<Vec<_>>()
        },
        |fields| fields.to_vec(),
    );
    let mut names = BTreeSet::new();
    selected
        .into_iter()
        .map(|field| {
            if !names.insert(field.name.to_lowercase()) {
                return Err(problem(format!(
                    "Duplicate or case-colliding output column {}",
                    field.name
                )));
            }
            crate::check_user_identifier(&field.name)?;
            if field.name.eq_ignore_ascii_case("rowid") {
                return Err(problem(
                    "Source rowid shadows the document feature identity. Omit this attribute.",
                ));
            }
            let index = source.iter().position(|f| f.name() == field.name);
            let ty = match index {
                Some(i) => source[i].field_type(),
                None if fid == Some(&field.name) => OGRFieldType::OFTInteger64,
                None => return Err(problem(format!("Unknown selected field {}", field.name))),
            };
            let subtype = index
                .map(|i| super::inspect::field_subtype(defn, i))
                .transpose()?
                .flatten();
            if field.policy == FieldPolicy::Preserve && (!supported_type(ty) || subtype.is_some()) {
                return Err(problem(format!(
                    "{} cannot be stored unchanged. Omit it or explicitly convert it to text.",
                    field.name
                )));
            }
            if field.policy == FieldPolicy::Text && ty == OGRFieldType::OFTBinary {
                return Err(problem(format!(
                    "{} contains binary data. Omit this field to continue.",
                    field.name
                )));
            }
            Ok(Column {
                source: index,
                ty: if field.policy == FieldPolicy::Text {
                    OGRFieldType::OFTString
                } else {
                    ty
                },
                field,
            })
        })
        .collect()
}

// OGR's string getter returns an empty string for an unset field. Preserve
// SQL NULL for both absent properties and explicit nulls, including XY inputs.
fn has_value(feature: &Feature<'_>, index: usize) -> Result<bool, DataError> {
    let index = i32::try_from(index).map_err(problem)?;
    Ok(unsafe { gdal_sys::OGR_F_IsFieldSetAndNotNull(feature.c_feature(), index) } != 0)
}

fn source_text(feature: &Feature<'_>, index: usize) -> Result<Option<String>, DataError> {
    if has_value(feature, index)? {
        Ok(feature.field_as_string(index)?)
    } else {
        Ok(None)
    }
}

fn distinct_name(preferred: &str, columns: &[Column]) -> String {
    let mut name = preferred.to_owned();
    while columns
        .iter()
        .any(|c| c.field.name.eq_ignore_ascii_case(&name))
    {
        name.push('_');
    }
    name
}

fn geometry_family_ok(ty: OGRwkbGeometryType::Type) -> bool {
    matches!(
        geometry_type_flatten(ty),
        OGRwkbGeometryType::wkbUnknown
            | OGRwkbGeometryType::wkbPoint
            | OGRwkbGeometryType::wkbMultiPoint
            | OGRwkbGeometryType::wkbLineString
            | OGRwkbGeometryType::wkbMultiLineString
            | OGRwkbGeometryType::wkbPolygon
            | OGRwkbGeometryType::wkbMultiPolygon
            | OGRwkbGeometryType::wkbGeometryCollection
            | OGRwkbGeometryType::wkbNone
    )
}

impl FrozenIntake {
    pub fn prepare_table(
        &self,
        selection: &TableSelection,
        scratch: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<StagedIntakeTable, DataError> {
        self.prepare_table_bounded(
            selection,
            scratch,
            super::IntakeLimits::default().total_bytes,
            progress,
        )
    }

    pub fn prepare_table_bounded(
        &self,
        selection: &TableSelection,
        scratch: &Path,
        remaining: u64,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<StagedIntakeTable, DataError> {
        let remaining = remaining.min(super::IntakeLimits::default().total_bytes);
        super::source::check_space(scratch, 0)?;
        let _offline = Offline::enter()?;
        let path = self.dataset_path(&selection.member)?;
        let format = IntakeFormat::of(&path).ok_or_else(|| problem("Unrecognized table member"))?;
        if format.is_raster() {
            return Err(problem("Use the raster intake parameters for an image"));
        }
        let source = match &selection.read_policy {
            Some(policy) => {
                super::tabular::read(&path, format, &selection.layer, policy, &mut || progress(0))?
                    .into_dataset(selection, &mut || progress(0))?
            }
            None if format == IntakeFormat::Xlsx => {
                return Err(problem("Choose a worksheet range and header policy first"));
            }
            None => open_dataset(&path, format, &mut || progress(0))?,
        };
        let unknown = format == IntakeFormat::GeoPackage
            && super::gpkg::unknown_srs_tables(&source)?.contains(&selection.layer);
        let mut layer = source.layer_by_name(&selection.layer)?;
        let fid = super::inspect::fid_column(&layer)?;
        let columns = columns(layer.defn(), fid.as_deref(), selection.fields.as_deref())?;
        let declared = layer.defn().geom_fields().collect::<Vec<_>>();
        let mut xy = None;
        let (ty, source_crs) = match &selection.geometry {
            GeometrySelection::AttributeTable => (OGRwkbGeometryType::wkbNone, None),
            GeometrySelection::Declared => match declared.as_slice() {
                [] => (OGRwkbGeometryType::wkbNone, None),
                [g] => (
                    g.field_type(),
                    if unknown { None } else { g.spatial_ref().ok() },
                ),
                _ => {
                    return Err(problem(
                        "Multiple geometry columns require a qualified adapter",
                    ));
                }
            },
            GeometrySelection::Xy { x, y } => {
                let index = |name: &str| {
                    layer
                        .defn()
                        .fields()
                        .position(|f| f.name() == name)
                        .ok_or_else(|| problem(format!("Coordinate field {name} does not exist")))
                };
                if x == y {
                    return Err(problem("Choose distinct X and Y fields"));
                }
                xy = Some((index(x)?, index(y)?));
                (OGRwkbGeometryType::wkbPoint, None)
            }
        };
        if !geometry_family_ok(ty) {
            return Err(problem(format!(
                "Unsupported geometry family {}",
                geometry_type_to_name(ty)
            )));
        }
        let srs = match (ty, source_crs, selection.missing_crs.as_deref()) {
            (OGRwkbGeometryType::wkbNone, _, None) => None,
            (OGRwkbGeometryType::wkbNone, _, Some(_)) => {
                return Err(problem(
                    "An attribute-only table has no coordinate reference system",
                ));
            }
            (_, Some(srs), None) => Some(srs),
            (_, Some(_), Some(_)) => {
                return Err(problem(
                    "Source CRS is declared. Use a reprojection operation to change it.",
                ));
            }
            (_, None, None) => return Err(problem("Choose the source CRS for these coordinates")),
            (_, None, Some(s)) => Some(
                crate::vector::spatial_ref_without_io(s)
                    .filter(|crs| crs.is_projected() || crs.is_geographic())
                    .ok_or_else(|| {
                        problem("Choose a self-contained geographic or projected source CRS")
                    })?,
            ),
        };
        if !progress(0) {
            return Err(problem("Local intake cancelled"));
        }
        let directory = tempfile::Builder::new()
            .prefix("carto-intake-table-")
            .tempdir_in(scratch)
            .map_err(problem)?;
        let mut output = DriverManager::get_driver_by_name("GPKG")?
            .create_vector_only(directory.path().join("selected.gpkg"))?;
        let geom_name = distinct_name("geom", &columns);
        let fid = format!("FID={}", distinct_name("fid", &columns));
        let geom_col = format!("GEOMETRY_NAME={geom_name}");
        let geometry = if ty == OGRwkbGeometryType::wkbNone {
            None
        } else {
            Some(geom_name)
        };
        let target = output.create_layer(LayerOptions {
            name: "intake",
            srs: srs.as_ref(),
            ty,
            options: Some(&[&fid, &geom_col, "SPATIAL_INDEX=NO"]),
        })?;
        for c in &columns {
            FieldDefn::new(&c.field.name, c.ty)?.add_to_layer(&target)?;
        }
        // Materialize the empty schema before beginning the row transaction:
        // GDAL otherwise defers table creation until the first write and tries
        // to build feature-count triggers for a rolled-back table on close.
        output.flush_cache()?;
        let transaction = output.start_transaction()?;
        let target = transaction.layer_by_name("intake")?;
        let mut rows = 0_u64;
        let undeclared_encoding = format == IntakeFormat::Shapefile
            && gdal::Metadata::metadata_item(&layer, "SOURCE_ENCODING", "SHAPEFILE")
                .is_none_or(|e| e.is_empty());
        let declared_count = layer.try_feature_count();
        let mut features = layer.features();
        loop {
            unsafe { gdal_sys::CPLErrorReset() };
            let Some(feature) = features.next() else {
                if unsafe { gdal_sys::CPLGetLastErrorType() } >= gdal_sys::CPLErr::CE_Failure {
                    return Err(problem("GDAL could not read all source features"));
                }
                break;
            };
            if rows >= 10_000_000 {
                return Err(problem(
                    "Sublayer exceeds the 10 million record intake budget",
                ));
            }
            if rows.is_multiple_of(128) {
                super::source::check_space(scratch, 0)?;
                if std::fs::metadata(directory.path().join("selected.gpkg"))
                    .map_err(problem)?
                    .len()
                    > remaining
                {
                    return Err(problem(
                        "Normalized table exceeds the shared output byte budget",
                    ));
                }
            }
            if !progress(rows) {
                return Err(problem("Local intake cancelled"));
            }
            let mut dest = Feature::new(target.defn())?;
            if let Some((x, y)) = xy {
                let x = source_text(&feature, x)?;
                let y = source_text(&feature, y)?;
                match (x, y) {
                    (None, None) => {}
                    (Some(x), Some(y)) => {
                        let coordinate = |v: &str| {
                            v.trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|v| v.is_finite())
                                .ok_or_else(|| {
                                    problem(format!(
                                        "Invalid coordinate at source row {}",
                                        rows + 1
                                    ))
                                })
                        };
                        let mut point = Geometry::empty(OGRwkbGeometryType::wkbPoint)?;
                        point.add_point_2d((coordinate(&x)?, coordinate(&y)?));
                        dest.set_geometry(point)?;
                    }
                    _ => {
                        return Err(problem(format!(
                            "Incomplete coordinate pair at source row {}",
                            rows + 1
                        )));
                    }
                }
            } else if geometry.is_some()
                && !unsafe { gdal_sys::OGR_F_GetGeometryRef(feature.c_feature()) }.is_null()
            {
                let g = feature.geometry_by_index(0)?;
                if !geometry_family_ok(g.geometry_type()) || !g.is_valid() {
                    return Err(problem(format!(
                        "Unsupported or invalid geometry at source row {}",
                        rows + 1
                    )));
                }
                dest.set_geometry(g.clone())?;
            }
            for (i, c) in columns.iter().enumerate() {
                let Some(index) = c.source else {
                    let value = feature
                        .fid()
                        .map(i64::try_from)
                        .transpose()
                        .map_err(problem)?
                        .ok_or_else(|| {
                            problem("Source is missing its declared feature identifier")
                        })?;
                    if c.field.policy == FieldPolicy::Text {
                        dest.set_field_string(i, &value.to_string())?;
                    } else {
                        dest.set_field_integer64(i, value)?;
                    }
                    continue;
                };
                if !has_value(&feature, index)? {
                    dest.set_field_null(i)?;
                    continue;
                }
                if undeclared_encoding
                    && c.ty == OGRFieldType::OFTString
                    && feature
                        .field_as_string(index)?
                        .is_some_and(|s| !s.is_ascii())
                {
                    return Err(problem(format!(
                        "Field {} has non-ASCII DBF text and no declared encoding. Supply a .cpg sidecar or omit it.",
                        c.field.name
                    )));
                }
                if c.field.policy == FieldPolicy::Text {
                    match feature.field_as_string(index)? {
                        Some(v) => dest.set_field_string(i, &v)?,
                        None => dest.set_field_null(i)?,
                    }
                } else {
                    match feature.field(index)? {
                        Some(v) => dest.set_field(i, &v)?,
                        None => dest.set_field_null(i)?,
                    }
                }
            }
            dest.create(&target)?;
            rows += 1;
        }
        if !progress(rows) {
            return Err(problem("Local intake cancelled"));
        }
        if declared_count.is_some_and(|count| count != rows) {
            return Err(problem("Source feature count differs from the rows read"));
        }
        transaction.commit()?;
        output.close()?;
        if std::fs::metadata(directory.path().join("selected.gpkg"))
            .map_err(problem)?
            .len()
            > remaining
        {
            return Err(problem("Normalized table exceeds the staging byte budget"));
        }
        Ok(StagedIntakeTable {
            directory,
            manifest: TableMaterialization {
                member: selection.member.clone(),
                layer: selection.layer.clone(),
                rows,
                geometry,
                source_crs: srs.map(IntakeCrs::read).transpose()?,
                fields: columns.into_iter().map(|c| c.field).collect(),
            },
        })
    }
}
