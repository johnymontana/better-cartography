//! GEBCO_2026 anonymous, conditional NetCDF ranges (#357). These layouts
//! describe ONLY the byte-identical, contiguous arrays in this edition.
//! No remote GDAL, OPeNDAP, archive or WMS fallback.
use carto_catalog::gebco::{
    self, CELLS_PER_DEGREE, COLUMNS, MISSING, MISSING_TID, Product, ROWS, Variant, Window,
};
use carto_catalog::{
    AcquisitionPlan, Catalog, Completeness, CredentialRef, DatasetDescriptor, ResolvedAsset, Stage,
};
use carto_data::http::HttpRequest;
use carto_data::numeric_window::{NativeGrid, NativeSamples};

use super::AcquisitionFailure;
use super::checkpoint::{digest, require_space};
use super::pinned_files::{Client, check_interval, strong};
use super::runner::StageContext;
use super::terrain::{StagedTerrainTile, TerrainDelivered, TerrainRunner};
use super::transfer::failure;
use crate::SessionError;

pub(crate) struct GebcoRunner;

fn verify(reason: &str) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

pub(super) fn detail(descriptor: &DatasetDescriptor) -> String {
    format!(
        "{}. Native 15 arc-second cells in EPSG:4326. Metres positive up relative to assumed mean sea level. Shallow-water datums may differ. {}",
        descriptor.title,
        gebco::WARNING
    )
}

fn native_grid(d: &DatasetDescriptor, w: Window, product: Product) -> NativeGrid {
    let step = 1. / CELLS_PER_DEGREE;
    let b = w.bounds();
    NativeGrid {
        size: (w.width as usize, w.height as usize),
        transform: [b.west, step, 0., b.north, 0., -step],
        nodata: MISSING,
        product: d.id.clone(),
        credit: d.licence.attribution.clone().unwrap_or_default(),
        warning: detail(d),
        categorical: product.include_tid,
    }
}

#[derive(Clone, Copy)]
struct Layout {
    header: u64,
    header_digest: &'static str,
    longitude: u64,
    latitude: u64,
    data: u64,
    stride: u64,
}

const ELEVATION: Layout = Layout {
    header: 21596,
    header_digest: "c279b18e74294a7207d7c01b863dd92690d9328b1d5f977e8e07456807cb6330",
    longitude: 21596,
    latitude: 712796,
    data: 1058396,
    stride: 2,
};

const TID: Layout = Layout {
    header: 6940,
    header_digest: "7484e2b589ef57bd640119bd43f062c83ffaac67c76953cceadceb53d5c93c59",
    longitude: 352540,
    latitude: 6940,
    data: 1043740,
    stride: 1,
};

impl Layout {
    fn validate(
        self,
        w: Window,
        mut read: impl FnMut(u64, u64) -> Result<Vec<u8>, SessionError>,
    ) -> Result<(), SessionError> {
        let l = self;
        if digest(read(0, l.header)?) != l.header_digest {
            return Err(verify(
                "The GEBCO header changed. Review the edition and storage layout.",
            ));
        }
        for (offset, origin, count, first, span) in [
            (l.longitude, 180., COLUMNS, w.col, w.width),
            (l.latitude, 90., ROWS, w.row, w.height),
        ] {
            for (start, n) in [(0, 1), (count - 1, 1), (first, span)] {
                let bytes = read(offset + 8 * u64::from(start), 8 * u64::from(n))?;
                if bytes.len() != n as usize * 8 {
                    return Err(verify("GEBCO coordinate sequence was truncated."));
                }
                l.check_axis(&bytes, start, origin)?;
            }
        }
        Ok(())
    }

    fn interval(self, w: Window, row: u32) -> (u64, u64) {
        let index = u64::from(row) * u64::from(COLUMNS) + u64::from(w.col);
        (
            self.data + index * self.stride,
            u64::from(w.width) * self.stride,
        )
    }

    fn check_axis(self, bytes: &[u8], start: u32, origin: f64) -> Result<(), SessionError> {
        for (i, value) in bytes.chunks_exact(8).enumerate() {
            let encoded = value.try_into().expect("eight bytes");
            let centre = if self.stride == 1 {
                f64::from_be_bytes(encoded)
            } else {
                f64::from_le_bytes(encoded)
            };
            let expected = (f64::from(start) + i as f64 + 0.5) / CELLS_PER_DEGREE - origin;
            if !centre.is_finite() || (centre - expected).abs() > 1e-10 {
                return Err(verify(
                    "GEBCO grid registration, extent or axis order changed. No source types paired.",
                ));
            }
        }
        Ok(())
    }
}

struct Source<'a> {
    asset: &'a ResolvedAsset,
    etag: &'a str,
    length: u64,
    layout: Layout,
    cache: Option<String>,
}

impl<'a> Source<'a> {
    fn new(asset: &'a ResolvedAsset, layout: Layout) -> Result<Self, SessionError> {
        let length = layout.data + u64::from(COLUMNS) * u64::from(ROWS) * layout.stride;
        if asset.bytes != Some(length) {
            return Err(verify("Unexpected GEBCO release length."));
        }
        let etag =
            strong(asset.etag.as_deref()).ok_or_else(|| verify("No strong GEBCO validator."))?;
        Ok(Self {
            asset,
            etag,
            length,
            layout,
            cache: None,
        })
    }

    /// Only payload blocks may be resumed. Every attempt rechecks the
    /// source header and registration before any checkpoint is used.
    fn read(&self, cx: &StageContext<'_>, at: u64, len: u64) -> Result<Vec<u8>, SessionError> {
        if cx.cancelled() {
            return Err(SessionError::Cancelled);
        }
        if len == 0
            || len > carto_catalog::DOWNLOAD_CHUNK_BYTES
            || len > cx.limits().chunk_bytes as u64
            || at.checked_add(len).is_none_or(|end| end > self.length)
        {
            return Err(verify(
                "GEBCO interval exceeds the approved source or buffer.",
            ));
        }
        let saved = cx.checkpoint.zip(self.cache.as_deref());
        if let Some((cache, key)) = saved
            && let Some(bytes) = cache.borrow_mut().reuse(key, at, len).map_err(failure)?
        {
            return Ok(bytes);
        }
        let client = Client {
            credential: &CredentialRef::None,
        };
        let url = &self.asset.location;
        let request = HttpRequest {
            range: Some((at, at + len - 1)),
            if_match: Some(self.etag),
            ..client.request(cx, url, len as usize)
        };
        let response = client.send_partial(cx, request)?;
        if at < self.layout.data {
            cx.metadata_payload(response.bytes.len() as u64)?;
        }
        if response.status == 200 {
            return Err(verify(
                "The server ignored the GEBCO range. Stopped before accepting the full file. No archive fallback.",
            ));
        }
        check_interval(&response, url, self.etag, self.length, at, len)?;
        if let Some((cache, key)) = saved {
            cache
                .borrow_mut()
                .store(key, at, &response.bytes)
                .map_err(failure)?;
        }
        Ok(response.bytes)
    }

    fn validate(&mut self, cx: &StageContext<'_>, w: Window) -> Result<(), SessionError> {
        self.layout.validate(w, |at, len| self.read(cx, at, len))?;
        if let Some(cache) = cx.checkpoint {
            self.cache = Some(
                cache
                    .borrow_mut()
                    .bind(&self.asset.location, self.etag, self.length)
                    .map_err(failure)?,
            );
        }
        Ok(())
    }

    fn row(
        &self,
        cx: &StageContext<'_>,
        w: Window,
        row: u32,
        product: Product,
    ) -> Result<Vec<u8>, SessionError> {
        // The validated grid dimensions bound all offsets below 7.5 GB.
        let stride = self.layout.stride;
        let (offset, len) = self.layout.interval(w, row);
        if w.cached() {
            let cached = match (stride, product.variant) {
                (1, _) => gebco::SOLENT_TID,
                (_, Variant::Surface) => gebco::SOLENT_ELEVATION,
                (_, Variant::SubIce) => gebco::SOLENT_SUB_ICE,
            };
            let s = gebco::SOLENT;
            let at = u64::from((row - s.row) * s.width + (w.col - s.col)) * stride;
            return Ok(cached[at as usize..(at + len) as usize].to_vec());
        }
        self.read(cx, offset, len)
    }
}

impl TerrainRunner for GebcoRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::Download,
            Stage::Verify,
            Stage::ClipWrite,
            Stage::AddLayer,
        ]
    }

    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<TerrainDelivered, SessionError> {
        cx.enter(Stage::ResolveRelease)?;
        let w = Window::covering(plan.area.bounds)
            .filter(|w| w.supported())
            .ok_or_else(|| verify("Choose a smaller GEBCO extent."))?;
        let p =
            Product::for_id(&plan.dataset_id).ok_or_else(|| verify("Unknown GEBCO product."))?;
        // Never follow locations from an imported plan, project or service.
        let d = Catalog::bundled()
            .describe(&plan.dataset_id)
            .ok_or_else(|| verify("Unknown GEBCO release."))?;
        if d != descriptor
            || plan.release != d.release
            || !plan.clip
            || d.pinned_assets.len() != 1 + usize::from(p.include_tid)
        {
            return Err(verify(
                "Review a fresh GEBCO plan with the published edition and matching grids.",
            ));
        }
        Self::acquire_window(cx, d, w, p)
    }
}

impl GebcoRunner {
    fn acquire_window(
        cx: &mut StageContext<'_>,
        d: &DatasetDescriptor,
        w: Window,
        p: Product,
    ) -> Result<TerrainDelivered, SessionError> {
        let (_, bytes) = w.transfer(p);
        let cap = cx.limits().max_download_bytes;
        if bytes > cap {
            return Err(AcquisitionFailure::SizeCap { bytes, cap }.into());
        }
        let output = w.staging_bytes(p);
        require_space(cx.staging(), 2 * output + bytes).map_err(failure)?;
        let mut height = Source::new(&d.pinned_assets[0], ELEVATION)?;
        let mut tid = d
            .pinned_assets
            .get(1)
            .map(|a| Source::new(a, TID))
            .transpose()?;
        if !w.cached() {
            let max_probe = ELEVATION.header.max(8 * u64::from(w.width.max(w.height)));
            if max_probe > cx.limits().chunk_bytes as u64 {
                return Err(verify(
                    "The transfer buffer cannot fit the required GEBCO metadata.",
                ));
            }
            height.validate(cx, w)?;
            if let Some(types) = &mut tid {
                types.validate(cx, w)?;
            }
        }
        cx.enter(Stage::Download)?;
        let mut samples = NativeSamples {
            metres: Vec::with_capacity(w.cells() as usize),
            codes: p
                .include_tid
                .then(|| Vec::with_capacity(w.cells() as usize)),
        };
        // Both source arrays ascend from south to north. Reverse rows once,
        // retaining even positive depths and zero elevations without a mask.
        let row_bytes = u64::from(w.width) * (2 + u64::from(p.include_tid));
        for (i, row) in (w.row..w.row + w.height).rev().enumerate() {
            if cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            let raw = height.row(cx, w, row, p)?;
            samples.metres.extend(
                raw.chunks_exact(2)
                    .map(|v| i16::from_le_bytes([v[0], v[1]])),
            );
            if let (Some(source), Some(codes)) = (&tid, &mut samples.codes) {
                let raw = source.row(cx, w, row, p)?;
                codes.extend(raw.into_iter().map(|v| {
                    if v as i8 == MISSING_TID {
                        MISSING
                    } else {
                        i16::from(v as i8)
                    }
                }));
            }
            cx.bytes(
                (i as u64 + 1) * row_bytes,
                Some(u64::from(w.height) * row_bytes),
            )?;
        }

        cx.enter(Stage::Verify)?;
        require_space(cx.staging(), 2 * output).map_err(failure)?;
        let path = cx.staging().join("gebco.tif");
        native_grid(d, w, p)
            .write_checked(&path, samples)
            .map_err(|_| {
                verify("The signed GEBCO window failed write or verification. Check free space.")
            })?;
        if path.metadata().map_err(failure)?.len() > output {
            return Err(verify("GEBCO output exceeds reviewed storage."));
        }
        let mut transformations = vec![
            "Single native window, no mosaic or water mask. No resampling. Stored north up. Elevation missing −32767. Vertical CRS tag EPSG:5831 as supplied, no datum conversion.".into(),
        ];
        if p.include_tid {
            transformations.push(format!("Band 2 retains native categorical source codes. TID missing 127 stored as −32767. Matched cell centres and WGS84 axes despite unnamed TID WKT datum. Published TID metadata DOI {} is truncated. Matched by reviewed edition and source validators only.",gebco::TID_DOI));
        }
        if w.cached() {
            transformations.push("Verified Solent extract bundled with the app.".into());
        }
        Ok(TerrainDelivered {
            tiles: vec![StagedTerrainTile {
                path,
                cropped: true,
                cell_bounds: w.bounds(),
                location: d.pinned_assets[0].location.clone(),
            }],
            assets: d.pinned_assets.clone(),
            delivered_detail: Some(detail(d)),
            transformations,
            no_tile: vec![],
            no_tile_why: "",
            completeness: Completeness::Complete,
            encoding: None,
            mosaic: None,
        })
    }
}

enum LocalUse {
    Inspect,
    Export,
}

/// An opaque managed lease, never a path obtained from the document.
fn checked_local(
    s: &crate::Session,
    id: &str,
    usage: LocalUse,
) -> Result<
    (
        Product,
        NativeSamples,
        crate::terrain_assets::ManagedAssetLease,
    ),
    SessionError,
> {
    use carto_core::terrain::TerrainLocation;
    let mismatch = || verify("No matching managed GEBCO window. Add the published edition again.");
    let report = s.layer_source(id)?.ok_or_else(mismatch)?;
    let snap = report.snapshot;
    let d = Catalog::bundled()
        .describe(&snap.dataset_id)
        .ok_or_else(mismatch)?;
    let product = Product::for_id(&snap.dataset_id).ok_or_else(mismatch)?;
    // A verified grid remains evidence even when terms change. Only the
    // native export can satisfy the conditional use: read_checked below
    // verifies the embedded credit and limitations before the byte copy.
    if matches!(usage, LocalUse::Export)
        && (!matches!(
            report.rights.redistribution,
            carto_catalog::UseDecision::Allowed | carto_catalog::UseDecision::Conditional
        ) || s
            .catalog()
            .describe(&snap.dataset_id)
            .is_none_or(|current| current.pinned_assets != d.pinned_assets))
    {
        return Err(super::problem(
            "/catalog/rights",
            "catalog_use_restricted",
            "The installed GEBCO edition or terms have changed. Review the source in Catalog before exporting a new copy.",
        ));
    }
    let w = Window::covering(snap.requested_area.bounds)
        .filter(|w| w.supported())
        .ok_or_else(mismatch)?;
    let b = w.bounds();
    let delivered_matches = snap.delivered_area.is_some_and(|a| {
        [
            (a.west, b.west),
            (a.east, b.east),
            (a.south, b.south),
            (a.north, b.north),
        ]
        .iter()
        .all(|(got, want)| (got - want).abs() <= 1e-12)
    });
    if snap.provider_id != "gebco"
        || snap.release != d.release
        || snap.completeness != Completeness::Complete
        || snap.resolved_assets != d.pinned_assets
        || !delivered_matches
        || snap.attribution != d.licence.attribution
        || snap.licence != d.licence
    {
        return Err(mismatch());
    }
    let doc = s.terrain_document(id)?;
    let [source] = doc.sources.as_slice() else {
        return Err(mismatch());
    };
    let TerrainLocation::Managed { file } = &source.location else {
        return Err(mismatch());
    };
    let grid = native_grid(d, w, product);
    if source.provenance.dataset != d.id
        || !source
            .horizontal_crs
            .as_ref()
            .is_some_and(carto_data::numeric_window::is_wgs84)
        || source.band.band != 1
        || source.band.scale != 1.
        || source.band.offset != 0.
        || source.band.vertical_unit != carto_core::terrain::VerticalUnit::Metres
        || source.band.nodata != carto_core::terrain::TerrainNodata::Value(f64::from(MISSING))
        || source.size != Some([w.width.into(), w.height.into()])
        || !source.geo_transform.is_some_and(|gt| {
            gt.iter()
                .zip(grid.transform)
                .all(|(a, b)| (a - b).abs() <= 1e-12)
        })
        || file.bytes > w.staging_bytes(product)
    {
        return Err(mismatch());
    }
    let lease = s
        .terrain_assets
        .require(std::slice::from_ref(file))?
        .pop()
        .ok_or_else(mismatch)?;
    let path = lease.path();
    let meta = path.symlink_metadata().map_err(|_| mismatch())?;
    if !meta.is_file()
        || meta.len() != file.bytes
        || super::sha256_file(path).map_err(|_| mismatch())? != file.sha256
    {
        return Err(mismatch());
    }
    let samples = grid.read_checked(path).map_err(|_| mismatch())?;
    if samples.codes.as_ref().is_some_and(|values| {
        values
            .iter()
            .any(|v| *v != MISSING && !(-128..=126).contains(v))
    }) {
        return Err(mismatch());
    }
    Ok((product, samples, lease))
}

impl crate::Session {
    /// The Assistant cannot supply or guess a layer. Use exactly the current
    /// host selection or report that the answer is unknown.
    pub fn selected_gebco_evidence(&self) -> Result<gebco::GebcoEvidence, SessionError> {
        if let Some(host) = self.host_context()
            && let [id] = host.selected_layer_ids.as_slice()
            && host.revision == self.revision()
        {
            return self.gebco_evidence(id);
        }
        Ok(gebco::GebcoEvidence::unknown())
    }

    /// Source categories for the native window of one selected layer.
    /// Fail closed with a redacted answer when pairing cannot be proven.
    pub fn gebco_evidence(&self, layer_id: &str) -> Result<gebco::GebcoEvidence, SessionError> {
        self.existing_layer(layer_id)?;
        Ok(match checked_local(self, layer_id, LocalUse::Inspect) {
            Ok((product, samples, _)) => gebco::GebcoEvidence::from_verified(
                product,
                &samples.metres,
                samples.codes.as_deref(),
            ),
            Err(_) => gebco::GebcoEvidence::unknown(),
        })
    }

    /// User-chosen local destination. Copy the verified original grid, never
    /// M2's projected, interpolated or styled display. Refuse an overwrite.
    pub fn export_gebco(
        &self,
        layer_id: &str,
        destination: &std::path::Path,
    ) -> Result<(), SessionError> {
        let (_, _, lease) = checked_local(self, layer_id, LocalUse::Export)?;
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        require_space(parent, lease.descriptor().bytes).map_err(failure)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(failure)?;
        let mut file = std::fs::File::open(lease.path()).map_err(failure)?;
        let n = std::io::copy(
            &mut std::io::Read::take(&mut file, lease.descriptor().bytes),
            &mut temp,
        )
        .map_err(failure)?;
        if n != lease.descriptor().bytes
            || super::sha256_file(temp.path()).map_err(failure)? != lease.descriptor().sha256
        {
            return Err(verify("GEBCO data changed during export."));
        }
        temp.persist_noclobber(destination)
            .map_err(|e| failure(e.error))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "gebco_tests.rs"]
mod tests;
