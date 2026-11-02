use super::{FrozenIntake, FrozenMember, IntakeFormat, IntakeLimits, problem};
use crate::DataError;
use gdal::{
    Dataset, DatasetOptions, DriverManager, GdalOpenFlags, Metadata,
    spatial_ref::SpatialRef,
    vector::{
        LayerAccess, field_type_to_name, geometry_type_has_m, geometry_type_has_z,
        geometry_type_to_name,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

/// Adapter availability in this linked build. The report and possible losses
/// travel through the same typed API to the native sheet and controlled tools.
#[derive(Debug, Serialize, JsonSchema)]
pub struct IntakeMatrix {
    pub version: u32,
    pub gdal_version: String,
    pub limits: IntakeLimits,
    pub adapters: Vec<IntakeAdapter>,
    /// Driver presence alone is not an implemented domain adapter.
    pub specialized: Vec<SpecializedAdapter>,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct IntakeAdapter {
    pub format: IntakeFormat,
    pub driver: String,
    pub available: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SpecializedAdapter {
    pub format: String,
    pub driver: String,
    pub driver_installed: bool,
    pub qualified: bool,
    pub requirement: String,
}

pub fn intake_matrix() -> IntakeMatrix {
    let examples = [
        "source.gpkg",
        "source.geojson",
        "source.shp",
        "source.csv",
        "source.tsv",
        "source.xlsx",
        "source.parquet",
        "source.tif",
        "source.png",
        "source.jpg",
    ];
    let adapters = examples
        .iter()
        .map(|example| {
            let path = Path::new(example);
            let format = IntakeFormat::of(path).expect("matrix entries have a qualified extension");
            let driver = format.driver(path);
            IntakeAdapter {
                format,
                driver: driver.to_owned(),
                available: format == IntakeFormat::Xlsx
                    || DriverManager::get_driver_by_name(driver).is_ok(),
            }
        })
        .collect();
    IntakeMatrix {
        version: 2,
        gdal_version: gdal::version::version_info("RELEASE_NAME"),
        limits: IntakeLimits::default(),
        adapters,
        specialized: [
            ("GPX tracks, routes and waypoints", "GPX", "#435"),
            ("KML/KMZ styling and resources", "LIBKML", "#436"),
            ("Read-only FileGDB", "OpenFileGDB", "#437"),
        ]
        .into_iter()
        .map(|(format, driver, owner)| SpecializedAdapter {
            format: format.into(),
            driver: driver.into(),
            driver_installed: DriverManager::get_driver_by_name(driver).is_ok(),
            qualified: false,
            requirement: owner.into(),
        })
        .collect(),
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct IntakeInspection {
    pub container: FrozenMember,
    pub snapshot_sha256: String,
    pub version: u32,
    pub members: Vec<FrozenMember>,
    pub datasets: Vec<DatasetPreview>,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct DatasetPreview {
    pub member: String,
    pub format: IntakeFormat,
    pub driver: String,
    pub tables: Vec<TablePreview>,
    pub raster: Option<RasterPreview>,
    pub diagnostics: Vec<String>,
}
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct TablePreview {
    pub name: String,
    pub feature_count: Option<u64>,
    pub fields: Vec<FieldPreview>,
    pub geometries: Vec<GeometryPreview>,
    pub encoding: Option<String>,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FieldPreview {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_identifier: bool,
    pub declared_width: i32,
    pub declared_precision: i32,
}
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GeometryPreview {
    pub name: String,
    pub family: String,
    pub has_z: bool,
    pub has_m: bool,
    pub crs: Option<IntakeCrs>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IntakeCrs {
    pub authority: Option<String>,
    pub wkt: String,
    pub horizontal_unit: Option<String>,
}
impl IntakeCrs {
    pub(super) fn read(srs: SpatialRef) -> Result<Self, DataError> {
        Ok(Self {
            authority: srs.authority().ok(),
            wkt: srs.to_wkt()?,
            horizontal_unit: if srs.is_geographic() {
                srs.angular_units_name()
            } else {
                srs.linear_units_name()
            },
        })
    }
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct RasterPreview {
    pub size: [usize; 2],
    pub bands: Vec<BandPreview>,
    pub transform: Option<[f64; 6]>,
    pub crs: Option<IntakeCrs>,
    pub layout: Option<String>,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct BandPreview {
    pub color_interpretation: String,
    pub number: usize,
    pub data_type: String,
    pub unit: String,
    pub no_data: Option<String>,
    pub scale: Option<f64>,
    pub offset: Option<f64>,
}

impl FrozenIntake {
    pub fn inspect(
        &self,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<IntakeInspection, DataError> {
        let _offline = super::offline::Offline::enter()?;
        let mut datasets = Vec::new();
        for member in &self.datasets {
            if !keep_going() {
                return Err(problem("Local intake cancelled"));
            }
            let path = self.dataset_path(member)?;
            let format =
                IntakeFormat::of(&path).ok_or_else(|| problem("No adapter for dataset"))?;
            let driver = format.driver(&path);
            let mut preview = DatasetPreview {
                member: member.clone(),
                format,
                driver: driver.to_owned(),
                tables: vec![],
                raster: None,
                diagnostics: vec![],
            };
            if let Err(error) = self.inspect_member(&path, &mut preview, keep_going) {
                if !keep_going() {
                    return Err(problem("Local intake cancelled"));
                }
                preview.tables.clear();
                preview.raster = None;
                preview.diagnostics.push(error.to_string());
                if matches!(format, IntakeFormat::Csv | IntakeFormat::Tsv) {
                    // A delimiter or source encoding can make the default GDAL reader fail.
                    // Keep a sheet entry so the caller can choose the explicit reader.
                    preview.tables.push(TablePreview {
                        name: path
                            .file_stem()
                            .and_then(|p| p.to_str())
                            .unwrap_or(member)
                            .to_owned(),
                        feature_count: None,
                        fields: vec![],
                        geometries: vec![],
                        encoding: None,
                        warnings: vec![
                            "Choose a delimiter, encoding and header before importing this table."
                                .into(),
                        ],
                    });
                }
            }
            datasets.push(preview);
        }
        Ok(IntakeInspection {
            container: self.container().clone(),
            snapshot_sha256: self.snapshot_sha256()?,
            version: 1,
            members: self.members.clone(),
            datasets,
        })
    }

    fn inspect_member(
        &self,
        path: &Path,
        preview: &mut DatasetPreview,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<(), DataError> {
        if preview.format == IntakeFormat::Xlsx {
            let workbook = super::workbook::Workbook::open(path, keep_going)?;
            preview.tables = workbook
                .sheet_names()
                .map(|name| TablePreview {
                    name: name.to_owned(),
                    feature_count: None,
                    fields: vec![],
                    geometries: vec![],
                    encoding: Some("SpreadsheetML UTF-8".into()),
                    warnings: vec![
                        "Choose a range and header, then preview stored cell values.".into(),
                    ],
                })
                .collect();
            if preview.tables.is_empty() {
                return Err(problem("Workbook has no worksheets"));
            }
            return Ok(());
        }
        let dataset = open_dataset(path, preview.format, keep_going)?;
        let unknown = if preview.format == IntakeFormat::GeoPackage {
            super::gpkg::unknown_srs_tables(&dataset)?
        } else {
            Default::default()
        };
        if preview.format.is_raster() {
            let [w, h] = dataset.raster_size().into();
            if dataset.raster_count() > 2048 {
                return Err(problem("Raster has more than 2048 bands"));
            }
            let mut bands = vec![];
            for number in 1..=dataset.raster_count() {
                if !keep_going() {
                    return Err(problem("Local intake cancelled"));
                }
                let band = dataset.rasterband(number)?;
                bands.push(BandPreview {
                    color_interpretation: band.color_interpretation().name(),
                    number,
                    data_type: band.band_type().name(),
                    unit: band.unit(),
                    no_data: super::raster::no_data(&band),
                    scale: band.scale(),
                    offset: band.offset(),
                });
            }
            let crs = self
                .raster_crs(&dataset, &preview.member)?
                .map(IntakeCrs::read)
                .transpose()?;
            let transform = dataset.geo_transform().ok();
            if transform.is_none() {
                preview.diagnostics.push("No georeferencing transform. Use Place Image in Layout for unregistered artwork.".into());
            }
            if crs.is_none() {
                preview.diagnostics.push(
                    "Choose an explicit source CRS before mapping these raster coordinates.".into(),
                );
            }
            preview.raster = Some(RasterPreview {
                size: [w, h],
                bands,
                crs,
                transform,
                layout: dataset.metadata_item("LAYOUT", "IMAGE_STRUCTURE"),
            });
        } else {
            if dataset.layer_count() > 512 {
                return Err(problem("Dataset has more than 512 sublayers"));
            }
            for i in 0..dataset.layer_count() {
                if !keep_going() {
                    return Err(problem("Local intake cancelled"));
                }
                let layer = dataset.layer(i)?;
                let defn = layer.defn();
                let mut fields = vec![];
                let mut warnings = vec![];
                let encoding = layer
                    .metadata_item("SOURCE_ENCODING", "SHAPEFILE")
                    .filter(|e| !e.is_empty());
                if preview.format == IntakeFormat::Shapefile && encoding.is_none() {
                    warnings.push("DBF character encoding is undeclared. Non-ASCII text needs an explicit .cpg sidecar.".into());
                }
                if preview.format == IntakeFormat::GeoParquet {
                    warnings.push("The Parquet driver exposes nested struct members as separate fields. Only selected fields are stored; nested structure is not reconstructed.".into());
                }
                for (index, f) in defn.fields().enumerate() {
                    if fields.len() >= 2048 {
                        return Err(problem("Sublayer has more than 2048 fields"));
                    }
                    let subtype = field_subtype(defn, index)?;
                    let mut data_type = field_type_to_name(f.field_type());
                    if let Some(subtype) = subtype {
                        data_type = format!("{data_type} ({subtype})");
                        warnings.push(format!("{} uses {subtype}. Choose Convert to text to store the driver's string representation, or omit this field.", f.name()));
                    }
                    if f.name().eq_ignore_ascii_case("rowid")
                        || crate::check_user_identifier(&f.name()).is_err()
                    {
                        warnings.push(format!(
                            "{} uses a reserved document identifier. Omit this field.",
                            f.name()
                        ));
                    }
                    if !super::table::supported_type(f.field_type()) {
                        warnings.push(format!("{} is {data_type}. Omit this field or select an explicit supported conversion.",f.name()));
                    }
                    fields.push(FieldPreview {
                        name: f.name(),
                        data_type,
                        nullable: f.is_nullable(),
                        primary_identifier: false,
                        declared_width: f.width(),
                        declared_precision: f.precision(),
                    });
                }
                if let Some(name) = fid_column(&layer)? {
                    fields.push(FieldPreview {
                        name,
                        data_type: "Integer64".into(),
                        nullable: false,
                        primary_identifier: true,
                        declared_width: 0,
                        declared_precision: 0,
                    });
                }
                let mut geometries = vec![];
                for g in defn.geom_fields() {
                    let ty = g.field_type();
                    let crs = if unknown.contains(&layer.name()) {
                        None
                    } else {
                        g.spatial_ref().ok().map(IntakeCrs::read).transpose()?
                    };
                    if crs.is_none() {
                        warnings
                            .push("Choose a source CRS before importing these geometries.".into());
                    }
                    geometries.push(GeometryPreview {
                        name: g.name(),
                        family: geometry_type_to_name(ty),
                        has_z: geometry_type_has_z(ty),
                        has_m: geometry_type_has_m(ty),
                        crs,
                    });
                }
                preview.tables.push(TablePreview {
                    name: layer.name(),
                    feature_count: layer.try_feature_count(),
                    fields,
                    geometries,
                    encoding,
                    warnings,
                });
            }
        }
        Ok(())
    }

    pub(super) fn raster_crs(
        &self,
        dataset: &Dataset,
        member: &str,
    ) -> Result<Option<SpatialRef>, DataError> {
        let embedded = dataset.spatial_ref().ok();
        let sidecar = self
            .sidecar_crs(member)?
            .map(|s| SpatialRef::from_wkt(&s.wkt))
            .transpose()?;
        if let (Some(a), Some(b)) = (&embedded, &sidecar) {
            // Compare CRS definitions with the same data-axis convention.
            let mut a = a.clone();
            let mut b = b.clone();
            a.set_axis_mapping_strategy(
                gdal::spatial_ref::AxisMappingStrategy::TraditionalGisOrder,
            );
            b.set_axis_mapping_strategy(
                gdal::spatial_ref::AxisMappingStrategy::TraditionalGisOrder,
            );
            if a != b {
                return Err(problem(
                    "Projection sidecar and raster declare different coordinate reference systems",
                ));
            }
        }
        Ok(embedded.or(sidecar))
    }

    fn sidecar_crs(&self, name: &str) -> Result<Option<IntakeCrs>, DataError> {
        let wanted = Path::new(name).with_extension("prj");
        let Some(m) = self.members.iter().find(|m| {
            wanted
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&m.path))
        }) else {
            return Ok(None);
        };
        if m.bytes > 64 * 1024 {
            return Err(problem("Projection sidecar exceeds 64 KiB"));
        }
        let path = self.directory().join(&m.path);
        let wkt = fs::read_to_string(path).map_err(problem)?;
        Ok(Some(IntakeCrs::read(
            crate::vector::spatial_ref_without_io(&wkt).ok_or_else(|| {
                problem("The projection sidecar has no usable, self-contained CRS definition")
            })?,
        )?))
    }
}

pub(super) fn field_subtype(
    defn: &gdal::vector::Defn,
    index: usize,
) -> Result<Option<String>, DataError> {
    let field = unsafe {
        gdal_sys::OGR_FD_GetFieldDefn(defn.c_defn(), i32::try_from(index).map_err(problem)?)
    };
    if field.is_null() {
        return Err(problem("Missing declared source field"));
    }
    let subtype = unsafe { gdal_sys::OGR_Fld_GetSubType(field) };
    if subtype == gdal_sys::OGRFieldSubType::OFSTNone {
        return Ok(None);
    }
    let name = unsafe { std::ffi::CStr::from_ptr(gdal_sys::OGR_GetFieldSubTypeName(subtype)) };
    Ok(Some(name.to_str().map_err(problem)?.into()))
}

pub(super) fn fid_column(layer: &gdal::vector::Layer<'_>) -> Result<Option<String>, DataError> {
    let ptr = unsafe { gdal_sys::OGR_L_GetFIDColumn(layer.c_layer()) };
    if ptr.is_null() {
        return Ok(None);
    }
    let name = unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_str()
        .map_err(problem)?;
    Ok((!name.is_empty()).then(|| name.to_string()))
}

pub(super) fn open_dataset(
    path: &Path,
    format: IntakeFormat,
    keep_going: &mut dyn FnMut() -> bool,
) -> Result<Dataset, DataError> {
    if format == IntakeFormat::GeoJson {
        super::geojson::check_numbers(path, keep_going)?;
    }
    if format == IntakeFormat::GeoParquet {
        super::parquet::qualify(path)?;
    }
    let raster = format.is_raster();
    let flags = if raster {
        GdalOpenFlags::GDAL_OF_RASTER
    } else {
        GdalOpenFlags::GDAL_OF_VECTOR
    };
    let options: &[&str] = match format {
        IntakeFormat::Csv => &["SEPARATOR=COMMA", "AUTODETECT_TYPE=NO"],
        IntakeFormat::Tsv => &["SEPARATOR=TAB", "AUTODETECT_TYPE=NO"],
        IntakeFormat::GeoPackage => &["LIST_ALL_TABLES=NO", "IMMUTABLE=YES"],
        IntakeFormat::GeoJson => &["FLATTEN_NESTED_ATTRIBUTES=NO", "ARRAY_AS_STRING=YES"],
        IntakeFormat::GeoParquet => &["LISTS_AS_STRING_JSON=YES"],
        _ => &[],
    };
    let dataset = Dataset::open_ex(
        path,
        DatasetOptions {
            open_flags: flags | GdalOpenFlags::GDAL_OF_READONLY,
            allowed_drivers: Some(&[format.driver(path)]),
            open_options: Some(options),
            sibling_files: None,
        },
    )?;
    if format == IntakeFormat::GeoPackage {
        super::gpkg::qualify(&dataset)?;
    }
    Ok(dataset)
}
