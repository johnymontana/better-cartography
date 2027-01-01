//! Verify one immutable HydroSHEDS release before opening the shapefile.
//! Classify links on the final clipped set, never on the whole archive.
use super::runner::{Delivered, StageContext};
use crate::{AcquisitionFailure, PreparedVectorImport, SessionError};
use carto_catalog::hydrosheds::{Archive, Family, LINK_LIMIT, archives};
use carto_catalog::{Catalog, Completeness, DatasetDescriptor, Geometry, ResolvedAsset};
use carto_data::quote_ident;
use std::{fs::File, path::Path};

fn invalid(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

pub(super) fn review(d: &DatasetDescriptor) -> Result<Archive, SessionError> {
    let a = archives()
        .get(&d.product)
        .ok_or_else(|| invalid("Unknown HydroSHEDS product"))?;
    let installed = Catalog::bundled()
        .describe(&d.id)
        .ok_or_else(|| invalid("Unknown HydroSHEDS release"))?;
    #[cfg(any(test, feature = "test-support"))]
    if test_transport(d).is_some() {
        let mut local = installed.clone();
        local
            .network
            .destination_host
            .clone_from(&d.network.destination_host);
        if &local == d {
            return Ok(fixture(&d.product).0);
        }
    }
    if installed != d || a.sha1.is_none() || a.location() != d.source_location {
        return Err(invalid(
            "The HydroSHEDS release, source or terms changed. Review this product before adding.",
        ));
    }
    Ok(a.clone())
}

pub(super) fn check_size(a: &Archive, length: Option<u64>) -> Result<(), SessionError> {
    if length != Some(a.bytes) {
        return Err(invalid(
            "HydroSHEDS archive size is missing or differs from the pinned edition.",
        ));
    }
    Ok(())
}

pub(super) fn prepare(
    a: &Archive,
    d: &DatasetDescriptor,
    zip: &Path,
    mut asset: ResolvedAsset,
    cx: &mut StageContext<'_>,
) -> Result<Delivered, SessionError> {
    check_size(a, asset.bytes)?;
    if !a.verify(
        File::open(zip).map_err(|_| invalid("Cannot read the staged archive"))?,
        || cx.cancelled(),
    ) {
        if cx.cancelled() {
            return Err(SessionError::Cancelled);
        }
        return Err(invalid(
            "HydroSHEDS archive differs from the pinned publisher checksum.",
        ));
    }
    super::checkpoint::require_space(cx.staging(), a.expanded).map_err(super::transfer::failure)?;
    if let Some(cache) = cx.checkpoint {
        cache
            .borrow_mut()
            .staged(a.expanded)
            .map_err(super::transfer::failure)?;
    }
    let file =
        carto_data::hydrosheds::unpack(zip, cx.staging(), &a.stem, a.expanded, || cx.cancelled())
            .map_err(|e| {
            if cx.cancelled() {
                SessionError::Cancelled
            } else {
                invalid(format!("HydroSHEDS archive extraction failed. {e}"))
            }
        })?;
    let info =
        carto_data::vector_info(&file).map_err(|_| invalid("Unreadable HydroSHEDS shapefile"))?;
    if info.driver != "ESRI Shapefile"
        || info.layers.len() != 1
        || info.layers[0].crs != Some(carto_core::Crs::WGS84)
        || info.layers[0].feature_count != a.features
    {
        return Err(invalid(
            "HydroSHEDS expects one EPSG:4326 shapefile with the reviewed feature count.",
        ));
    }
    asset.published_checksum = a.sha1.as_ref().map(|hash| format!("sha1:{hash}"));
    asset.bbox = d.pinned_assets[0].bbox;
    cx.bytes(a.bytes, Some(a.bytes))?;
    Ok(Delivered {
        firms: None,
        file,
        assets: vec![asset],
        delivered_detail: d.detail.clone(),
        delivered_count: Some(a.features),
        duplicate_ids: vec![],
        completeness: Completeness::Complete,
        lookout: None,
        transformations: vec![format!(
            "Read {} in EPSG:4326. Retain original source units and measurements after selection. {LINK_LIMIT}",
            a.stem
        )],
    })
}

pub(super) fn annotate(
    vector: &PreparedVectorImport,
    d: &DatasetDescriptor,
) -> Result<Vec<String>, SessionError> {
    let a = archives()
        .get(&d.product)
        .ok_or_else(|| invalid("Unknown HydroSHEDS product"))?;
    let (table, geom) = vector
        .table()
        .ok_or_else(|| invalid("Missing HydroSHEDS vector layer"))?;
    let db = vector.candidate();
    let t = quote_ident(table);
    let key = &d
        .feature_key
        .as_ref()
        .ok_or_else(|| invalid("Missing source key"))?
        .column;
    let columns = db.describe(table)?;
    if d.columns.iter().any(|required| {
        !columns.iter().any(|c| {
            let text = required.data_type == "text" && required.name != "PFAF_ID";
            required.name == c.name
                && if text {
                    c.data_type == "VARCHAR"
                } else {
                    matches!(
                        c.data_type.as_str(),
                        "INTEGER" | "BIGINT" | "DOUBLE" | "SMALLINT"
                    )
                }
        })
    }) {
        return Err(invalid(
            "HydroSHEDS fields or types differ from the selected product.",
        ));
    }
    let types = db.geometry_types(table, geom)?;
    if types.is_empty()
        || types.iter().any(|v| {
            !matches!(
                (d.geometry, v.as_str()),
                (Geometry::Lines, "LINESTRING" | "MULTILINESTRING")
                    | (Geometry::Polygons, "POLYGON" | "MULTIPOLYGON")
                    | (Geometry::Points, "POINT")
            )
        })
    {
        return Err(invalid("Unexpected geometry for this HydroSHEDS product."));
    }
    let k = quote_ident(key);
    let bad = match a.family() {
        Family::Rivers => {
            "NEXT_DOWN IS NULL OR NEXT_DOWN < 0 OR ORD_FLOW IS NULL OR ORD_FLOW NOT BETWEEN 1 AND 10".into()
        }
        Family::Basins(level) => format!(
            "NEXT_DOWN IS NULL OR NEXT_DOWN < 0 OR PFAF_ID IS NULL OR length(CAST(PFAF_ID AS VARCHAR)) <> {level} OR substr(CAST(HYBAS_ID AS VARCHAR),2,2) <> '{level:02}'"
        ),
        Family::Lakes => "Vol_src IS NULL OR Vol_src NOT IN (1,2,3)".into(),
    };
    if !db
        .query_json(&format!(
            "SELECT 1 FROM {t} WHERE {k} IS NULL OR {k} <= 0 OR {bad} LIMIT 1"
        ))?
        .is_empty()
    {
        return Err(invalid(
            "Invalid HydroSHEDS identifier, rank or basin hierarchy.",
        ));
    }
    let mut steps = vec![];
    // DuckDB cannot commit an UPDATE followed by more ALTERs on the same
    // table. Finish the schema first and annotate both fields in one pass.
    let mut sql = String::new();
    let mut assignments = Vec::new();
    match a.family() {
        Family::Rivers => {
            sql.push_str(&format!(
                "ALTER TABLE {t} ADD COLUMN river_style_role VARCHAR;"
            ));
            assignments.push("river_style_role=CASE WHEN ORD_FLOW <= 4 THEN 'large' WHEN ORD_FLOW <= 6 THEN 'medium' ELSE 'small' END".to_owned());
            steps.push("Display roles use ORD_FLOW classes 1–4, 5–6 and 7–10. Keep all raw orders, original lengths (km), areas (km²), mean flow (m³/s) and HYBAS_L12.".into());
        }
        Family::Basins(level) => {
            sql.push_str(&format!(
                "ALTER TABLE {t} ALTER COLUMN PFAF_ID SET DATA TYPE VARCHAR;
                 ALTER TABLE {t} ADD COLUMN basin_level INTEGER;"
            ));
            assignments.push(format!("basin_level={level}"));
            steps.push(format!("Keep standard level {level:02} Pfafstetter codes as text, distances in km and areas in km². ENDO=2 with a positive NEXT_DOWN indicates a virtual link."));
        }
        Family::Lakes => {
            sql.push_str(&format!("ALTER TABLE {t} ADD COLUMN depth_basis VARCHAR;"));
            assignments.push("depth_basis=CASE Vol_src WHEN 3 THEN 'modelled volume' WHEN 1 THEN 'reported lake volume' WHEN 2 THEN 'reported reservoir volume' ELSE 'unknown' END".to_owned());
            steps.push("Pour points only. Depth_avg (m) is derived from reported or modelled volume divided by area (km²). No soundings or shoreline geometry.".into());
        }
    }
    if a.family() != Family::Lakes {
        sql.push_str(&format!(
            "ALTER TABLE {t} ADD COLUMN downstream_link VARCHAR;"
        ));
        assignments.push(format!(
            "downstream_link=CASE WHEN NEXT_DOWN = 0 THEN 'terminal'
             WHEN NEXT_DOWN IN (SELECT {k} FROM {t}) THEN 'internal' ELSE 'external' END"
        ));
        steps.push("Mark NEXT_DOWN as terminal, internal or external to this selection. Preserve the original IDs without routing or repair.".into());
    }
    sql.push_str(&format!("UPDATE {t} SET {};", assignments.join(", ")));
    db.alter_table(table, &sql)?;
    Ok(steps)
}

#[cfg(any(test, feature = "test-support"))]
fn fixture(product: &str) -> (Archive, Vec<u8>) {
    use base64::Engine;
    let json: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../testdata/hydrosheds/fixtures.json"
    ))
    .unwrap();
    let record = &json[product];
    let archive = serde_json::from_value(record["archive"].clone()).unwrap();
    let zip = base64::engine::general_purpose::STANDARD
        .decode(record["zip"].as_str().unwrap())
        .unwrap();
    (archive, zip)
}

#[cfg(any(test, feature = "test-support"))]
impl crate::Session {
    /// Install one synthetic, pinned ZIP for cross-crate acquisition tests.
    /// No path, replacement checksum or publisher URL comes from the caller.
    #[doc(hidden)]
    pub fn hydro_fixture_for_test(&mut self, product: &str, base_url: &str) -> Vec<u8> {
        let address: std::net::SocketAddr =
            base_url.strip_prefix("http://").unwrap().parse().unwrap();
        assert!(address.ip().is_loopback() && address.port() != 0);
        let (_, bytes) = fixture(product);
        let mut d = self
            .catalog_describe(&format!("hydrosheds.{product}"))
            .unwrap();
        d.network.destination_host = address.to_string();
        assert!(test_transport(&d).is_some());
        self.set_acquisition_catalog(std::sync::Arc::new(
            Catalog::from_bundle(carto_catalog::DescriptorBundle {
                include_census: false,
                include_hydrosheds: false,
                schema_version: 1,
                cached_on: "2026-12-29".into(),
                descriptors: vec![d],
            })
            .unwrap(),
        ));
        bytes
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn test_transport(d: &DatasetDescriptor) -> Option<String> {
    let host = d
        .network
        .destination_host
        .parse::<std::net::SocketAddr>()
        .ok()?;
    (host.ip().is_loopback()
        && host.port() != 0
        && d.provider_id == carto_catalog::hydrosheds::PROVIDER
        && matches!(
            d.product.as_str(),
            "rivers-na" | "basins-na-06" | "basins-na-12" | "lakes"
        ))
    .then(|| format!("http://{host}/{}.zip", d.product))
}

#[cfg(test)]
#[path = "hydrosheds_tests.rs"]
mod tests;
