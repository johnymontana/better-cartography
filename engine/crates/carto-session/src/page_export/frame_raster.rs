//! A frame's box, or a page with exactly one frame, on its actual raster
//! lattice. Page placement and map-view rotation are distinct (ADR 0015).
use super::{pixels, refuse};
use crate::{
    ExportProgress, ExportSize, JobRegistry, JobRequest, RasterExportJob, RasterExportOptions,
    RasterFormat, Session, SessionError, Started, TiffCompression,
};
use carto_core::{
    Crs,
    art::{
        ArtId, ArtKind, ArtNode, IDENTITY, Page, PageId, apply_transform, frame, group, transform,
    },
    geo::Bbox,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameRasterFormat {
    Png,
    Tiff,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameRasterOptions {
    /// A native picker can bind its choices to one document instance/revision.
    #[serde(default)]
    pub basis: Option<FrameRasterBasis>,
    pub page_id: Option<PageId>,
    /// With a frame ID, export just that frame in its own axes. Otherwise
    /// export the complete page and invert its only frame's placement.
    pub frame_id: Option<ArtId>,
    pub format: FrameRasterFormat,
    pub dpi: f64,
    #[serde(default)]
    pub world_file: bool,
    #[serde(default)]
    pub include_bleed: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FrameRasterExport {
    pub document_id: carto_core::DocumentId,
    pub revision: u64,
    pub page_id: PageId,
    pub frame_id: ArtId,
    pub frame_only: bool,
    pub crs: Crs,
    /// GDAL pixel-corner coefficients in the frame CRS.
    pub geo_transform: [f64; 6],
    /// Outer pixel corners in clockwise raster order, top left first.
    pub footprint: [[f64; 2]; 4],
    pub width: u32,
    pub height: u32,
    pub files: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

pub struct FrameRasterJob {
    raster: RasterExportJob,
    report: FrameRasterExport,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FrameRasterTarget {
    pub page_id: PageId,
    pub page_name: String,
    pub frame_id: ArtId,
    pub frame_name: String,
    pub visible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameRasterBasis {
    pub document_id: carto_core::DocumentId,
    pub revision: u64,
    pub instance: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FrameRasterTargets {
    pub basis: FrameRasterBasis,
    pub frames: Vec<FrameRasterTarget>,
}

impl FrameRasterBasis {
    fn of(s: &Session) -> Self {
        Self {
            document_id: s.document_id(),
            revision: s.revision(),
            instance: s.terrain_instance(),
        }
    }
}

impl Session {
    /// Lightweight native selector. Frame visibility includes its ancestor groups.
    pub fn frame_raster_targets(&self) -> FrameRasterTargets {
        fn collect(
            page: &Page,
            nodes: &[ArtNode],
            parent_visible: bool,
            frames: &mut Vec<FrameRasterTarget>,
        ) {
            for node in nodes {
                let visible = parent_visible && node.visible;
                match &node.kind {
                    ArtKind::Frame { .. } => frames.push(FrameRasterTarget {
                        page_id: page.id,
                        page_name: page.name.clone(),
                        frame_id: node.id,
                        frame_name: node.name.clone(),
                        visible,
                    }),
                    ArtKind::Group { children, .. } => collect(page, children, visible, frames),
                    _ => (),
                }
            }
        }
        let mut frames = Vec::new();
        for page in &self.project.pages {
            collect(page, &page.items, true, &mut frames);
        }
        FrameRasterTargets {
            basis: FrameRasterBasis::of(self),
            frames,
        }
    }

    pub fn prepare_frame_raster(
        &self,
        options: &FrameRasterOptions,
    ) -> Result<FrameRasterJob, SessionError> {
        if let Some(basis) = &options.basis {
            if basis.document_id != self.document_id() || basis.instance != self.terrain_instance()
            {
                return Err(refuse(
                    "/basis",
                    "The document was replaced. Reopen Export to select a frame.",
                ));
            }
            if basis.revision != self.revision() {
                return Err(SessionError::StaleRevision {
                    expected: basis.revision,
                    actual: self.revision(),
                });
            }
        }
        if options.frame_id.is_none()
            && options.format == FrameRasterFormat::Png
            && !options.world_file
        {
            return Err(refuse(
                "/world_file",
                "A georeferenced PNG needs a world file and .prj. Choose ordinary page PNG to export without them.",
            ));
        }
        let standalone = options.frame_id.is_some();
        if standalone && options.include_bleed {
            return Err(refuse(
                "/include_bleed",
                "Bleed belongs to the full page. Export the frame without bleed.",
            ));
        }
        let page = match (options.page_id, options.frame_id) {
            (Some(id), _) => self
                .project
                .page(id)
                .ok_or_else(|| SessionError::PageNotFound(id.to_string()))?,
            (None, Some(id)) => self
                .project
                .pages
                .iter()
                .find(|p| p.art(id).is_some())
                .ok_or_else(|| {
                    refuse(
                        "/frame_id",
                        "The selected frame is no longer in the document.",
                    )
                })?,
            (None, None) => return Err(refuse("/page_id", "Choose a page or a map frame.")),
        };
        let node = match options.frame_id {
            Some(id) => page
                .art(id)
                .ok_or_else(|| refuse("/frame_id", "The selected frame is not on this page."))?,
            None => {
                if group::visible_nodes(&page.items)
                    .iter()
                    .any(|n| matches!(n.kind, ArtKind::TerrainFrame { .. }))
                {
                    return Err(refuse(
                        "/page_id",
                        "An oblique terrain view cannot share a world file. Select a single plan frame or export an unregistered page.",
                    ));
                }
                let nodes = group::all_nodes(&page.items);
                let mut frames = nodes
                    .into_iter()
                    .filter(|n| matches!(n.kind, ArtKind::Frame { .. }));
                let node = frames.next().ok_or_else(|| {
                    refuse(
                        "/page_id",
                        "This page has no map frame to georeference. Choose plain page export.",
                    )
                })?;
                if frames.next().is_some() {
                    return Err(refuse(
                        "/page_id",
                        "A page with multiple map frames cannot have one georeference. Choose a single frame or export a plain page image.",
                    ));
                }
                node
            }
        };
        if matches!(node.kind, ArtKind::TerrainFrame { .. }) {
            return Err(refuse(
                "/frame_id",
                "An oblique terrain view has no uniform ground scale. Select a plan frame for a world file.",
            ));
        }
        let ArtKind::Frame { w, h, view, .. } = &node.kind else {
            return Err(refuse("/frame_id", "Select a map frame."));
        };
        if !self.project.effectively_visible(node.id) {
            return Err(refuse(
                "/frame_id",
                "The map frame or a containing group is hidden.",
            ));
        }
        let crs = view.crs.as_ref().unwrap_or(&self.project.crs);
        let definition = crs.to_auth_string();
        let degrees = carto_data::geographic_degrees_per_unit(&definition);
        let size = if standalone {
            [*w, *h]
        } else {
            carto_render::page::output_size(page, options.include_bleed)
        };
        let (width, height) = pixels(size, options.dpi)?;
        if u64::from(width) * u64::from(height) > 1_000_000_000 {
            return Err(refuse(
                "/dpi",
                "The raster exceeds one billion pixels. Reduce the resolution.",
            ));
        }
        let crs_wkt = Some(carto_data::crs_wkt(&definition)?);
        let prj = options
            .world_file
            .then(|| carto_data::crs_esri_wkt(&definition))
            .transpose()?;
        let page_to_frame = if standalone {
            IDENTITY
        } else {
            let placed = self
                .project
                .world_transform(node.id)
                .and_then(|t| transform::invert(&t))
                .ok_or_else(|| {
                    refuse(
                        "/frame_id",
                        "The frame's page placement cannot be inverted.",
                    )
                })?;
            let bleed = if options.include_bleed {
                page.bleed_pt
            } else {
                0.0
            };
            transform::compose(&placed, &transform::translation(-bleed, -bleed))
        };
        let m = frame::resolved_units_per_point(view, *w, *h, degrees);
        let [cos, sin, ..] = transform::rotation(frame::turn_deg(view));
        let [x0, y0] = frame::from_local(view, *w, *h, degrees, [0., 0.]);
        let local_to_crs = [m * cos, m * sin, m * sin, -m * cos, x0, y0];
        let step = 72. / options.dpi;
        let affine = transform::compose(
            &local_to_crs,
            &transform::compose(&page_to_frame, &[step, 0., 0., step, 0., 0.]),
        );
        let [a, b, c, d, x, y] = affine;
        let footprint = [
            [0., 0.],
            [f64::from(width), 0.],
            [f64::from(width), f64::from(height)],
            [0., f64::from(height)],
        ]
        .map(|p| apply_transform(&affine, p));
        let mut extent = Bbox::new(x, y, x, y);
        for [px, py] in footprint {
            extent.min_x = extent.min_x.min(px);
            extent.max_x = extent.max_x.max(px);
            extent.min_y = extent.min_y.min(py);
            extent.max_y = extent.max_y.max(py);
        }
        if !extent.is_valid() || footprint.iter().flatten().any(|v| !v.is_finite()) {
            return Err(refuse(
                "/frame_id",
                "The frame cannot be represented by a finite raster footprint.",
            ));
        }
        let (dl, hazards) = if standalone {
            let local = Page {
                id: page.id,
                name: node.name.clone(),
                size_pt: size,
                bleed_pt: 0.,
                margins_pt: [0.; 4],
                guides: vec![],
                items: vec![ArtNode {
                    transform: IDENTITY,
                    ..node.clone()
                }],
            };
            // Grid label placement and other page-aware decoration look up
            // the frame in its owning project. Give them the same local axes
            // and page furniture that the raster actually contains.
            let isolated = carto_core::Project {
                pages: vec![local],
                ..self.project.clone()
            };
            self.compile_export_composition(&isolated, &isolated.pages[0], false)?
        } else {
            self.compile_export_composition(&self.project, page, options.include_bleed)?
        };
        let warnings = dl.warnings.clone();
        let geo_transform = [x, a, c, y, b, d];
        let format = match options.format {
            FrameRasterFormat::Png => RasterFormat::Png,
            FrameRasterFormat::Tiff => RasterFormat::Tiff {
                compression: TiffCompression::Deflate,
            },
        };
        let raster = RasterExportJob {
            hazards,
            preview_only: false,
            agent: self.agent_export_binding(),
            dl,
            options: RasterExportOptions {
                size: ExportSize::Pixels {
                    width,
                    height,
                    dpi: options.dpi,
                },
                format,
                world_file: options.world_file,
                ..RasterExportOptions::default()
            },
            width,
            height,
            pixels_per_point: options.dpi / 72.,
            extent,
            frame_transform: Some(geo_transform),
            crs_wkt,
            prj,
            tile: crate::DEFAULT_TILE,
        };
        Ok(FrameRasterJob {
            raster,
            report: FrameRasterExport {
                document_id: self.document_id(),
                revision: self.revision(),
                page_id: page.id,
                frame_id: node.id,
                frame_only: standalone,
                crs: crs.clone(),
                geo_transform,
                footprint,
                width,
                height,
                files: vec![],
                warnings,
            },
        })
    }
}

impl FrameRasterJob {
    pub fn run(
        &self,
        jobs: &JobRegistry,
        request: JobRequest,
        path: &Path,
        listener: &mut dyn FnMut(ExportProgress) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started<FrameRasterExport>, SessionError> {
        let suffix = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let matches = match self.raster.options.format {
            RasterFormat::Png => suffix == "png",
            RasterFormat::Tiff { .. } => matches!(suffix.as_str(), "tiff" | "tif"),
            _ => false,
        };
        if !matches {
            return Err(refuse(
                "/path",
                "The file extension must match the selected PNG or TIFF format.",
            ));
        }
        let started = self
            .raster
            .run_registered_unless_cancelled(jobs, request, path, listener, cancelled)?;
        Ok(started.map(|done| FrameRasterExport {
            files: done.files,
            ..self.report.clone()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_reads_every_argument;
    use gdal::{DriverManager, raster::Buffer};
    use serde_json::{Value, json};
    use std::process::Command;

    const CENTER: [f64; 2] = [652_049.036943, 5_207_105.327141];
    // Four 91m squares at known offsets from the centre of the synthetic
    // test sheet; each colour can occur only in its own square.
    const CONTROLS: [(i32, i32, [u8; 3]); 4] = [
        (-580, 40, [190, 20, 30]),
        (180, 400, [10, 180, 60]),
        (650, -160, [30, 55, 204]),
        (-260, -430, [200, 150, 15]),
    ];

    fn image(path: &Path) {
        let n = 512;
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<u8, _>(path, n, n, 3)
            .unwrap();
        ds.set_projection(&carto_data::crs_wkt("EPSG:32632").unwrap())
            .unwrap();
        ds.set_geo_transform(&[CENTER[0] - 2048., 8., 0., CENTER[1] + 2048., 0., -8.])
            .unwrap();
        for channel in 0..3 {
            let data = (0..n * n)
                .map(|i| {
                    let x = (i % n) as i32 * 8 - 2044;
                    let y = 2044 - (i / n) as i32 * 8;
                    CONTROLS
                        .iter()
                        .find(|(cx, cy, _)| (x - cx).abs() <= 45 && (y - cy).abs() <= 45)
                        .map_or(250, |(_, _, rgb)| rgb[channel])
                })
                .collect();
            ds.rasterband(channel + 1)
                .unwrap()
                .write((0, 0), (n, n), &mut Buffer::new((n, n), data))
                .unwrap();
        }
        ds.close().unwrap();
    }

    fn fixture(dir: &Path) -> (Session, PageId, ArtId) {
        let path = dir.join("control.tif");
        image(&path);
        let mut session = Session::new("Coordinate controls");
        session.set_crs("EPSG:32632").unwrap();
        session
            .import_raster(&path, Some("Survey controls"))
            .unwrap();
        let page = session
            .add_page(serde_json::from_value(json!({"size_pt":[480,410],"bleed_pt":9})).unwrap())
            .unwrap()
            .id;
        let frame = session
            .add_frame(
                &page.to_string(),
                serde_json::from_value(json!({
                    "name":"Survey frame","at_pt":[120,65],"size_pt":[288,216],"center":CENTER,
                    "scale_denominator":25000.0,"rotation_deg":30.0
                }))
                .unwrap(),
            )
            .unwrap()
            .node
            .id;
        session
            .set_art(
                &frame.to_string(),
                crate::ArtPatch {
                    // A separate art rotation relocates the whole frame on its page.
                    transform: Some(transform::compose(
                        &transform::translation(94., 70.),
                        &transform::rotation(12.),
                    )),
                    ..Default::default()
                },
            )
            .unwrap();
        session.project.view.rotation_deg = -23.;
        (session, page, frame)
    }

    fn path_samples(path: &Path) {
        let info = Command::new("gdalinfo")
            .arg("-json")
            .arg(path)
            .output()
            .unwrap();
        assert!(info.status.success());
        let json: Value = serde_json::from_slice(&info.stdout).unwrap();
        if path.extension().is_some_and(|ext| ext == "png") {
            // Verify the conventional GIS PRJ independently of GDAL PAM.
            let independent = Command::new("gdalinfo")
                .args(["--config", "GDAL_PAM_ENABLED", "NO", "-json"])
                .arg(path)
                .output()
                .unwrap();
            assert!(independent.status.success());
            let bare: Value = serde_json::from_slice(&independent.stdout).unwrap();
            let gt: [f64; 6] = serde_json::from_value(json["geoTransform"].clone()).unwrap();
            let world: [f64; 6] = serde_json::from_value(bare["geoTransform"].clone()).unwrap();
            for (a, b) in gt.into_iter().zip(world) {
                assert!((a - b).abs() < 1e-8);
            }
            let info = Command::new("gdalsrsinfo")
                .args(["-o", "epsg"])
                .arg(path.with_extension("prj"))
                .output()
                .unwrap();
            assert!(info.status.success());
            assert!(
                String::from_utf8(info.stdout)
                    .unwrap()
                    .contains("EPSG:32632")
            );
        }
        assert!(
            json["coordinateSystem"]["wkt"]
                .as_str()
                .unwrap()
                .contains("32632")
        );
        assert!(
            json["geoTransform"].is_array(),
            "the raster must reopen on its lattice"
        );
        for (dx, dy, expected) in CONTROLS {
            let sample = Command::new("gdallocationinfo")
                .args(["-valonly", "-geoloc"])
                .arg(path)
                .args([
                    (CENTER[0] + f64::from(dx)).to_string(),
                    (CENTER[1] + f64::from(dy)).to_string(),
                ])
                .output()
                .unwrap();
            assert!(sample.status.success());
            let actual: String = String::from_utf8(sample.stdout).unwrap();
            let actual: Vec<u8> = actual.lines().take(3).map(|s| s.parse().unwrap()).collect();
            assert_eq!(actual, expected, "world sample at {dx},{dy}");
        }
    }

    #[test]
    fn rotated_frame_samples_and_scoped_page_georeferencing() {
        let temp = tempfile::tempdir().unwrap();
        let qa = std::env::var_os("CARTO_FRAME_RASTER_QA_DIR").map(PathBuf::from);
        let dir = qa.as_deref().unwrap_or(temp.path());
        let (mut session, page, frame) = fixture(dir);
        if qa.is_some() {
            session
                .save_package(&dir.join("Survey controls.bcarto"))
                .unwrap();
        }
        let options = FrameRasterOptions {
            basis: None,
            page_id: Some(page),
            frame_id: Some(frame),
            format: FrameRasterFormat::Tiff,
            dpi: 300.,
            world_file: true,
            include_bleed: false,
        };
        let saved = session.project_json().unwrap();
        let job = session.prepare_frame_raster(&options).unwrap();
        let path = dir.join("rotated.tif");
        let done = job
            .run(
                &session.jobs(),
                JobRequest::default(),
                &path,
                &mut |_| true,
                &|| false,
            )
            .unwrap()
            .into_new()
            .unwrap();
        let info: Value = serde_json::from_slice(
            &Command::new("gdalinfo")
                .arg("-json")
                .arg(&path)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let gt: [f64; 6] = serde_json::from_value(info["geoTransform"].clone()).unwrap();
        assert_eq!(info["size"], json!([1200, 900]));
        // ADR0015 E11 independently calculated corner affine, six decimal places.
        let expected = [
            650472.934680,
            1.833087,
            1.058333,
            5207295.216338,
            1.058333,
            -1.833087,
        ];
        for (a, b) in gt.into_iter().zip(expected) {
            assert!((a - b).abs() < 0.000002, "{gt:?}");
        }
        let wf = std::fs::read_to_string(path.with_extension("tfw")).unwrap();
        let lines: Vec<f64> = wf.lines().map(|s| s.parse().unwrap()).collect();
        for (a, b) in lines.into_iter().zip([
            gt[1],
            gt[4],
            gt[2],
            gt[5],
            gt[0] + 0.5 * (gt[1] + gt[2]),
            gt[3] + 0.5 * (gt[4] + gt[5]),
        ]) {
            assert!((a - b).abs() < 1e-8);
        }
        assert_eq!(done.files.len(), 3);
        assert_eq!(saved, session.project_json().unwrap());
        path_samples(&path);

        // The complete page has a different origin (and can include bleed).
        let page_options = FrameRasterOptions {
            frame_id: None,
            include_bleed: true,
            ..options.clone()
        };
        let path = dir.join("complete.png");
        std::fs::write(path.with_added_extension("aux.xml"),
            "<PAMDataset><SRS>EPSG:4326</SRS><GeoTransform>-114,1,0,49,0,-1</GeoTransform></PAMDataset>").unwrap();
        session
            .prepare_frame_raster(&FrameRasterOptions {
                format: FrameRasterFormat::Png,
                ..page_options.clone()
            })
            .unwrap()
            .run(
                &session.jobs(),
                JobRequest::default(),
                &path,
                &mut |_| true,
                &|| false,
            )
            .unwrap();
        path_samples(&path);
        session
            .add_frame(
                &page.to_string(),
                serde_json::from_value(json!({})).unwrap(),
            )
            .unwrap();
        let refusal = session.prepare_frame_raster(&page_options).err().unwrap();
        if qa.is_some() {
            session
                .save_package(&dir.join("Two frames.bcarto"))
                .unwrap();
        }
        assert!(refusal.to_string().contains("multiple map frames"));
        assert!(session.prepare_frame_raster(&options).is_ok());
        assert!(
            session
                .prepare_page_export(&page.to_string(), &crate::PageExportOptions::default())
                .is_ok()
        );
    }

    #[test]
    fn isolated_grid_labels_ignore_other_frames_and_page_furniture() {
        use carto_core::art::{
            FontSpec, GridInterval,
            frame_grid::{FrameGrid, GridLabelFormat, GridLabels, GridSide},
        };
        let dir = tempfile::tempdir().unwrap();
        let (mut s, page, frame) = fixture(dir.path());
        let mut grid = FrameGrid::projected(None, GridInterval::Value(400.));
        grid.labels = Some(GridLabels {
            sides: [GridSide::Top, GridSide::Left].into_iter().collect(),
            format: GridLabelFormat::Metres,
            precision: 0,
            inside: true,
            offset_pt: 2.,
            font: FontSpec::new("Helvetica", 8.),
            color: carto_core::Color::BLACK,
        });
        s.set_frame_grids(&frame.to_string(), vec![grid]).unwrap();
        let options = FrameRasterOptions {
            basis: None,
            page_id: Some(page),
            frame_id: Some(frame),
            format: FrameRasterFormat::Png,
            dpi: 72.,
            world_file: false,
            include_bleed: false,
        };
        let original = s.prepare_frame_raster(&options).unwrap();
        s.set_art(
            &frame.to_string(),
            crate::ArtPatch {
                transform: Some(IDENTITY),
                ..Default::default()
            },
        )
        .unwrap();
        s.add_rect(
            &page.to_string(),
            serde_json::from_value(json!({
                "at_pt":[0,0], "size_pt":[288,216], "fill":"#ff0000"
            }))
            .unwrap(),
        )
        .unwrap();
        let covered = s.prepare_frame_raster(&options).unwrap();
        assert_eq!(original.report.footprint, covered.report.footprint);
        assert_eq!(
            original.raster.dl, covered.raster.dl,
            "frame content and label positions in box axes"
        );
    }

    #[test]
    fn frame_raster_registry_reads_every_argument() {
        let dir = tempfile::tempdir().unwrap();
        let (mut session, page, frame) = fixture(dir.path());
        let path = dir.path().join("approved.tif");
        assert_reads_every_argument(
            &mut session,
            "export.frame_raster.run",
            json!({
                "path":path,"options":{"page_id":page,"frame_id":frame,"format":"tiff","dpi":72.}
            }),
        );
        assert!(path.is_file());
        let options = FrameRasterOptions {
            basis: None,
            page_id: Some(page),
            frame_id: Some(frame),
            format: FrameRasterFormat::Tiff,
            dpi: 72.,
            world_file: true,
            include_bleed: false,
        };
        let before = std::fs::read(&path).unwrap();
        let job = session.prepare_frame_raster(&options).unwrap();
        assert!(
            job.run(
                &session.jobs(),
                Default::default(),
                &path,
                &mut |_| false,
                &|| false
            )
            .is_err()
        );
        assert_eq!(before, std::fs::read(&path).unwrap());
        assert!(!path.with_extension("tfw").exists());
        // A Stop received after the final strip but before sidecar
        // publication must preserve all three previous destination files.
        std::fs::write(path.with_extension("tfw"), b"old transform").unwrap();
        std::fs::write(path.with_extension("prj"), b"old CRS").unwrap();
        let last_strip = std::cell::Cell::new(false);
        let after_strip = std::cell::Cell::new(0);
        let error = job
            .run(
                &session.jobs(),
                Default::default(),
                &path,
                &mut |progress| {
                    last_strip.set(progress.done_rows == progress.total_rows);
                    true
                },
                &|| {
                    if last_strip.get() {
                        after_strip.set(after_strip.get() + 1);
                    }
                    after_strip.get() >= 2
                },
            )
            .err()
            .expect("cancelled");
        assert!(matches!(error, SessionError::Cancelled), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(
            std::fs::read(path.with_extension("tfw")).unwrap(),
            b"old transform"
        );
        assert_eq!(
            std::fs::read(path.with_extension("prj")).unwrap(),
            b"old CRS"
        );
    }
}
