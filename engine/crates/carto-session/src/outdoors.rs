//! Curated trails and public land records. Planning is offline. A host
//! inspection checks one item and exactly one independently pinned service
//! layer. It cannot search for a substitute, fetch an image or start Add.
use crate::acquisition::{AcquisitionLimits, civil_date, utc_today};
use crate::catalog_service::{
    CAPABILITIES_LIMIT, Fetch, arcgis, authority_of, invalid, sha256_hex,
};
use crate::{Session, SessionError};
use OutdoorSource::{Blm, PadUs, Usfs};
use carto_catalog::outdoors::{OutdoorComparison, OutdoorListing, OutdoorSource, OutdoorStatus};
use carto_catalog::{DatasetDescriptor, ServiceDescription};
use std::sync::atomic::AtomicBool;

/// Reviewed public portal references, including owner digests to avoid
/// storing a personal publisher login in the model or project.
struct Source {
    source: OutdoorSource,
    title: &'static str,
    publisher: &'static str,
    item: &'static str,
    owner_digest: &'static str,
    item_date: &'static str,
    endpoint: &'static str,
    fields: &'static str,
    evidence: &'static str,
    disclaimer: &'static str,
}

const SOURCES: &[Source] = &[
    Source {
        source: Usfs,
        title: "National Forest System Trails",
        publisher: "USFS",
        item: Usfs.item_id(),
        owner_digest: "e1f5441269bf924a79af19ebc7839801447dc18996eb7973489a7045feb294e3",
        item_date: "2022-08-25",
        endpoint: "https://apps.fs.usda.gov/arcx/rest/services/EDW/EDW_TrailNFSPublish_01/MapServer/0",
        fields: "objectid,trail_name,trail_cn,trail_no,hiker_pedestrian_managed,hiker_pedestrian_restricted,terra_motorized,mvum_symbol,globalid",
        evidence: "Check hiking restrictions and seasonal closures with the forest. Motor use and MVUM symbols are separate from pedestrian use.",
        disclaimer: "Trail presence does not grant access. Check closures and motor rules.",
    },
    Source {
        source: Blm,
        title: "Surface Management Agency",
        publisher: "BLM",
        item: Blm.item_id(),
        owner_digest: "0483befe2b3d65c303385a1145487416ba08b641e01ce53ce1ad4c7245389a18",
        item_date: "2025-11-07",
        endpoint: "https://services3.arcgis.com/T4QMspbfLg3qTGWY/arcgis/rest/services/Natl_BLM_SMA/FeatureServer",
        fields: "OBJECTID,SMA_ID,HOLD_ID,ADMIN_ST,ADMIN_UNIT_NAME,ADMIN_AGENCY_CODE,HOLD_AGENCY_CODE,SMA_13",
        evidence: "Administrator and holder codes identify responsible agencies. They do not establish title, a public route or right of entry.",
        disclaimer: "Surface management does not establish ownership or access.",
    },
    Source {
        source: PadUs,
        title: "PAD-US designations and access",
        publisher: "USGS",
        item: PadUs.item_id(),
        owner_digest: "13dd0f1e5ef0ce41ddb878c38c2eceb080ddd853c7de3083d06ff6256c31fd6f",
        item_date: "2026-07-30",
        endpoint: "https://services.arcgis.com/v01gqwM5QqNysAAi/arcgis/rest/services/Manager_Name_PADUS/FeatureServer",
        fields: "OBJECTID,Category,Mang_Name,Des_Tp,Unit_Nm,Src_Date,Source_PAID,Pub_Access,Access_Src,Access_Dt",
        evidence: "Read Pub_Access with its source and date for each designation. Missing or conflicting evidence leaves access unknown.",
        disclaimer: "Designations may overlap. Check current access with the manager.",
    },
];

impl Source {
    fn listing(&self) -> OutdoorListing {
        OutdoorListing {
            source: self.source,
            title: self.title.into(),
            publisher: self.publisher.into(),
            item_id: self.item.into(),
            item_date: self.item_date.into(),
            service_host: authority_of(self.endpoint),
            server: if self.source == Usfs {
                "MapServer"
            } else {
                "FeatureServer"
            }
            .into(),
            layer_id: 0,
            fields: self.fields.split(',').map(str::to_owned).collect(),
            evidence: self.evidence.into(),
            disclaimer: self.disclaimer.into(),
            checked_on: None,
            status: OutdoorStatus::Unchecked,
            message: "Listed only. Review the item and service before adding.".into(),
            dataset_id: None,
            release_id: None,
        }
    }
}

/// Only a completed inspection can supply the descriptor to the host.
pub struct OutdoorInspection {
    listing: OutdoorListing,
    description: Option<ServiceDescription>,
}

pub fn inspect(
    source: &str,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<OutdoorInspection, SessionError> {
    let chosen = match source {
        "usfs" => Usfs,
        "blm" => Blm,
        "pad_us" => PadUs,
        _ => return Err(invalid("/source", "range", "Choose usfs, blm or pad_us.")),
    };
    let source = SOURCES
        .iter()
        .find(|s| s.source == chosen)
        .expect("every outdoor source has a reference");
    inspect_with(source, &mut |url, limit| {
        arcgis::read(url, limit, limits, cancel)
    })
}

fn inspect_with(source: &Source, fetch: &mut Fetch<'_>) -> Result<OutdoorInspection, SessionError> {
    let mut listing = source.listing();
    listing.checked_on = Some(utc_today());
    let mut display_only = false;
    let result = (|| -> Result<ServiceDescription, SessionError> {
        let item_url = format!(
            "https://www.arcgis.com/sharing/rest/content/items/{}?f=json",
            source.item
        );
        let item = arcgis::response(&fetch(&item_url, CAPABILITIES_LIMIT)?)?;
        let changed = || {
            invalid(
                "/source",
                "mismatch",
                "The portal item, publisher or layer destination changed. No replacement was contacted.",
            )
        };
        let modified = item["modified"]
            .as_u64()
            .filter(|v| (1_000_000_000_000..4_102_444_800_000).contains(v))
            .ok_or_else(changed)?;
        if item["id"] != source.item
            || item["url"] != source.endpoint
            || item["owner"]
                .as_str()
                .is_none_or(|s| sha256_hex(s.as_bytes()) != source.owner_digest)
        {
            return Err(changed());
        }
        let item_date = civil_date((modified / 86_400_000) as i64);
        if item_date.as_str() < source.item_date
            || listing
                .checked_on
                .as_ref()
                .is_none_or(|checked| &item_date > checked)
        {
            return Err(changed());
        }
        listing.item_date = item_date;
        let request = arcgis::ItemRequest {
            item_id: listing.item_id.clone(),
            owner: source.publisher.into(),
            modified: modified.to_string(),
            host: listing.service_host.clone(),
            layer_id: Some(listing.layer_id),
            fields: listing.fields.clone(),
        };
        let mut result = arcgis::inspect_item(&request, &item, &mut |url, limit| {
            let response = fetch(url, limit)?;
            if url.ends_with("/0?f=json") {
                let v = arcgis::response(&response)?;
                display_only = !arcgis::restricted(&v)
                    && v["id"] == 0
                    && (matches!(v["type"].as_str(), Some("Raster Layer" | "Image Layer"))
                        || v["capabilities"].as_str().is_some_and(|c| {
                            c.split(',').any(|s| s.trim().eq_ignore_ascii_case("Map"))
                                && !c.split(',').any(|s| s.trim().eq_ignore_ascii_case("Query"))
                        }));
            }
            Ok(response)
        })?;
        let d = result.datasets.first_mut().ok_or_else(changed)?;
        let endpoint = d.service.as_ref().ok_or_else(changed)?;
        let layer = endpoint.arcgis.as_ref().ok_or_else(changed)?;
        if layer.server != listing.server
            || layer.layer_id != listing.layer_id
            || !listing
                .fields
                .iter()
                .all(|field| d.columns.iter().any(|c| &c.name == field))
        {
            return Err(changed());
        }
        d.title = format!("{} · {}", source.publisher, source.title);
        d.summary = format!(
            "{} {} {} {}",
            source.evidence, source.disclaimer, listing.item_date, d.summary
        );
        d.attribution_required = true;
        let release = format!(
            "Portal item {} dated {}, {} layer {}. {}",
            source.item, listing.item_date, layer.server, layer.layer_id, source.disclaimer
        );
        d.release.note = Some(release);
        listing.status = if d.unavailable.is_some() {
            OutdoorStatus::Empty
        } else {
            OutdoorStatus::QueryVerified
        };
        listing.message = d.unavailable.clone().unwrap_or_else(|| {
            let count = endpoint.number_matched.unwrap_or_default();
            format!("Verified 2D GeoJSON. {count} features in the service. Review the area, licence and costs for a local copy.")
        });
        listing.dataset_id = Some(d.id.clone());
        listing.release_id = Some(d.release.id.clone());
        Ok(result)
    })();
    let description = match result {
        Ok(d) => Some(d),
        Err(SessionError::Cancelled) => return Err(SessionError::Cancelled),
        Err(err) => {
            listing.status = if display_only {
                OutdoorStatus::DisplayOnly
            } else {
                OutdoorStatus::Unavailable
            };
            listing.message = if display_only {
                "Display only in the publisher’s map. No editable layer or access evidence.".into()
            } else {
                err.to_string()
            };
            None
        }
    };
    Ok(OutdoorInspection {
        listing,
        description,
    })
}

impl Session {
    pub fn catalog_record_outdoor(
        &mut self,
        inspection: OutdoorInspection,
    ) -> Result<(), SessionError> {
        let listing = inspection.listing;
        if let Some(d) = inspection.description {
            self.catalog_add_service(d)?;
        } else if let Some(previous) = self.outdoor_checks.get(&listing.source)
            && let (Some(id), Some(edition)) =
                (previous.dataset_id.clone(), previous.release_id.clone())
        {
            // The new inspection supersedes this listing's earlier proof.
            // Invalidate stale plans in the general catalog too. A separate
            // direct service inspection at that URL is not ours to remove.
            self.replace_service_descriptors(|_, existing| {
                existing
                    .iter()
                    .filter(|d| {
                        d.id != id
                            || d.release.id != edition
                            || source_of(d).is_none_or(|s| s.source != listing.source)
                    })
                    .cloned()
                    .collect()
            })?;
        }
        self.outdoor_checks.insert(listing.source, listing);
        Ok(())
    }

    pub fn catalog_outdoors(&self) -> OutdoorComparison {
        let listings = SOURCES
            .iter()
            .map(|s| {
                let Some(checked) = self.outdoor_checks.get(&s.source) else {
                    return s.listing();
                };
                if let Some(id) = &checked.dataset_id
                    && self
                        .catalog()
                        .describe(id)
                        .is_none_or(|d| Some(&d.release.id) != checked.release_id.as_ref())
                {
                    return s.listing();
                }
                checked.clone()
            })
            .collect();
        OutdoorComparison {
            listings,
            access: "Access unknown. Confirm the route and current restrictions with the manager before travel.".into(),
            overlap: "Keep overlapping designations separate. Counts describe records. A small PAD-US snapshot reports the area of the union once.".into(),
        }
    }
}

fn source_of(d: &DatasetDescriptor) -> Option<&'static Source> {
    let layer = d.service.as_ref()?.arcgis.as_ref()?;
    SOURCES.iter().find(|s| {
        Some(s.item) == layer.item_id.as_deref() && Some(s.publisher) == layer.owner.as_deref()
    })
}

/// Preserve the source identity and caveat alongside the user's own credit
/// in the working copy, reopened project and existing publication checks.
pub(crate) fn retain_credit(d: &mut DatasetDescriptor) {
    let Some(source) = source_of(d) else { return };
    let Some(credit) = d.licence.attribution.as_mut() else {
        return;
    };
    let Some(note) = d.release.note.as_ref() else {
        return;
    };
    let suffix = format!("{} · {note}", source.publisher);
    if !credit.ends_with(&suffix) {
        credit.push_str(" — ");
        credit.push_str(&suffix);
    }
}

/// The working copy keeps both records. This optional coverage estimate
/// never sums source acreages or changes geometry. Bound topology work and
/// skip wide/ambiguous extents instead of reporting a misleading total.
pub(crate) fn coverage(
    d: &DatasetDescriptor,
    prepared: &crate::PreparedVectorImport,
    count: Option<u64>,
) -> Option<String> {
    if source_of(d)?.source != PadUs {
        return None;
    }
    let area = || -> Option<f64> {
        if count? > 256 {
            return None;
        }
        let (table, column) = prepared.table()?;
        let table = carto_data::quote_ident(table);
        let g = carto_data::quote_ident(column);
        let row = |sql: &str| {
            let rows = prepared.candidate().query_json(sql).ok()?;
            serde_json::from_str::<serde_json::Value>(rows.first()?).ok()
        };
        let bounds = row(&format!(
            "SELECT sum(ST_NPoints({g})) AS vertices, max(ST_XMax({g})) - min(ST_XMin({g})) AS span FROM {table}"
        ))?;
        if bounds["vertices"].as_f64()? > 50000. || bounds["span"].as_f64()? >= 180. {
            return None;
        }
        // ArcGIS delivers lon/lat. DuckDB's ellipsoid function takes lat/lon.
        let total = row(&format!(
            "SELECT ST_Area_Spheroid(ST_FlipCoordinates(ST_Union_Agg({g}))) AS square_metres FROM {table} HAVING bool_and(ST_IsValid({g}))"
        ))?;
        total["square_metres"]
            .as_f64()
            .filter(|m| m.is_finite() && *m > 0.)
    };
    Some(match area() {
        Some(m) => format!(
            "Retained PAD-US polygons cover approximately {m:.0} m² with overlaps counted once."
        ),
        None => "PAD-US coverage unavailable. Keep the designation records separate and do not sum their areas.".into(),
    })
}

#[cfg(test)]
#[path = "outdoors_tests.rs"]
mod tests;
