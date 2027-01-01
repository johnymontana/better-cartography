use super::*;
use crate::UseDecision::{Conditional, Unknown};

// One verified file. The release identifies the serialized list of selected
// assets, while the individual asset's URN identifies the PBF bytes.
const SELECTION: &str = "d87945c3909030be8a57beba6d3ad271ff2d464d43991faf34b15f33381481ba";
const CREDIT: &str = "© OpenStreetMap contributors · openstreetmap.org/copyright";

fn local(preset: OsmPreset) -> (DatasetDescriptor, SourceSnapshot) {
    let name = preset.name();
    let mut d = Catalog::bundled()
        .describe(&format!("osm.liechtenstein-{name}"))
        .unwrap()
        .clone();
    let Coverage::Bounds(bounds) = d.coverage else {
        unreachable!()
    };
    let [asset] = d.pinned_assets.as_mut_slice() else {
        unreachable!()
    };
    assert_eq!(asset.location, SOURCE);
    assert_eq!(asset.sha256.as_deref(), Some(DIGEST));
    assert_eq!(asset.bytes, Some(BYTES));
    assert_eq!(d.licence.attribution.as_deref(), Some(CREDIT));
    asset.location = format!("urn:sha256:{DIGEST}");
    asset.last_modified = Some("2026-01-01T21:21:30Z".into());
    asset.bbox = Some(bounds);
    d.id = format!("{LOCAL}.{name}");
    d.provider_id = LOCAL.into();
    d.provider_name = "OpenStreetMap · Local PBF".into();
    d.product = name.into();
    d.title = format!("Local OSM · {name}");
    d.release.id = format!("pbf-{SELECTION}");
    d.release.verified_on = None;
    d.release.note = Some("Local OSM v0.6 · 3255783 bytes · 2026-01-01T21:21:30Z. ODbL confirmed by the user. Overlaps keep the newest object version. Missing members leave gaps.".into());
    d.source_location = format!("urn:sha256:{SELECTION}");
    d.network.destination_host = "Local files".into();
    d.network.can_reveal_area = false;

    // CLI receipts for the full typed bounds. Whole crossing ways extend
    // past the header box. Incomplete relations do not mean a partial file.
    let ([count, gaps, missing, dropped], [west, south, east, north]) = match preset {
        OsmPreset::Trails => (
            [8121, 88, 5391, 14],
            [9.4708885, 47.0464417, 9.6399353, 47.2785638],
        ),
        OsmPreset::Streets => (
            [5433, 0, 0, 0],
            [9.4726329, 47.0521002, 9.6176075, 47.2601044],
        ),
        OsmPreset::Water => (
            [853, 2, 184, 0],
            [9.4671489, 46.9688169, 9.6717077, 47.5258072],
        ),
    };
    let area = Area::freeze(
        AreaKind::TypedBounds { bounds },
        bounds,
        AREA_CRS,
        bounds.to_bbox(),
        1,
    )
    .unwrap();
    let snapshot = SourceSnapshot {
        dataset_id: d.id.clone(),
        provider_id: d.provider_id.clone(),
        release: d.release.clone(),
        plan_id: plan_id(&d.id, &d.release.id, &area, false, &d.title),
        requested_area: area,
        delivered_area: Some(GeographicBounds {
            west,
            south,
            east,
            north,
        }),
        requested_detail: d.detail.clone(),
        delivered_detail: Some(format!(
            "OSM {name} · {gaps} incomplete relations · {missing} missing or unsupported members · 0 invalid ways · {dropped} dropped features · 0 version conflicts"
        )),
        delivered_count: Some(count),
        completeness: Completeness::Complete,
        resolved_assets: d.pinned_assets.clone(),
        transformations: vec![
            format!(
                "PBF v0.6 {name} before area selection · {count} matching lines · 0 identical objects deduplicated · 0 IDs with conflicting versions, newest retained"
            ),
            format!(
                "0 invalid ways · {gaps} incomplete relations · {missing} missing or unsupported members · {dropped} features dropped. Complete member lines only. No replication."
            ),
        ],
        feature_key: d.feature_key.clone(),
        licence: d.licence.clone(),
        attribution: d.licence.attribution.clone(),
        retrieved_on: "2026-12-30".into(),
        credential: CredentialRef::None,
        overture: None,
        class_legend: None,
        survey: None,
        imagery: None,
        ogc_imagery: None,
        lookout: None,
        firms: None,
    };
    (d, snapshot)
}

#[track_caller]
fn publication(rights: EditionRights, printing: UseDecision) {
    assert_eq!(rights.printing, printing);
    assert_eq!(rights.embedding, Unknown);
    assert_eq!(rights.redistribution, Unknown);
}

#[test]
fn osm_local_verified_presets_keep_only_credited_printing_after_reopen() {
    for preset in [OsmPreset::Trails, OsmPreset::Streets, OsmPreset::Water] {
        let (d, snapshot) = local(preset);
        publication(d.edition_rights(), Conditional);
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        let saved = SourceSnapshot::from_stored(&serde_json::from_slice(&bytes).unwrap()).unwrap();
        assert_eq!(saved, snapshot);
        assert_eq!(saved.attribution_text().as_deref(), Some(CREDIT));
        publication(saved.edition_rights(Catalog::bundled()), Conditional);
    }
}

#[test]
fn osm_local_print_review_requires_the_same_installed_edition() {
    let (_, snapshot) = local(OsmPreset::Trails);
    let mut pin = Catalog::bundled()
        .describe("osm.liechtenstein-trails")
        .unwrap()
        .clone();
    pin.pinned_assets[0].sha256 = Some("0".repeat(64));
    let provider = BundledProvider::new(pin.provider_id.clone(), vec![pin]).unwrap();
    let changed = Catalog::from_providers(vec![Box::new(provider)], "2026-12-30").unwrap();
    publication(snapshot.edition_rights(&changed), Unknown);
}

#[test]
fn osm_local_selection_requires_the_installed_pin_terms_and_preset() {
    let (d, _) = local(OsmPreset::Trails);
    let refuse = |edit: fn(&mut DatasetDescriptor)| {
        let mut altered = d.clone();
        edit(&mut altered);
        publication(altered.edition_rights(), Unknown);
    };
    refuse(|d| d.licence.name = Some("Public domain".into()));
    refuse(|d| d.provider_id = "osm".into());
    refuse(|d| d.release.pinned = false);
    refuse(|d| d.pinned_assets[0].sha256 = Some("a".repeat(64)));
    refuse(|d| d.source_location.push('0'));
    refuse(|d| d.pinned_assets[0].location = SOURCE.into());
    refuse(|d| d.pinned_assets.push(d.pinned_assets[0].clone()));
    refuse(|d| d.product = "water".into());
}

#[test]
fn osm_local_stored_receipt_cannot_substitute_a_file_or_another_preset() {
    let (_, snapshot) = local(OsmPreset::Trails);
    let refuse = |edit: fn(&mut SourceSnapshot)| {
        let mut altered = snapshot.clone();
        edit(&mut altered);
        publication(altered.edition_rights(Catalog::bundled()), Unknown);
    };
    refuse(|s| s.licence.restrictions.clear());
    refuse(|s| s.provider_id = "osm".into());
    refuse(|s| s.attribution = None);
    refuse(|s| s.release.id.push('0'));
    refuse(|s| s.resolved_assets[0].bytes = Some(BYTES - 1));
    refuse(|s| s.resolved_assets[0].location.push('0'));
    refuse(|s| s.resolved_assets.push(s.resolved_assets[0].clone()));
    refuse(|s| s.dataset_id = "osm-local.water".into());
    refuse(|s| {
        s.completeness = Completeness::Partial {
            missing: "one file".into(),
        }
    });
    refuse(|s| {
        s.credential = CredentialRef::Profile {
            profile_id: "other".into(),
        }
    });
    refuse(|s| {
        s.overture = Some(OvertureSubset {
            options: Default::default(),
            local_sha256: DIGEST.into(),
        })
    });
}
