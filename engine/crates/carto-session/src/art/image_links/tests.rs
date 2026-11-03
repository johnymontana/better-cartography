use super::*;
use carto_data::placed_image::test_images::quadrants;
use serde_json::json;
use std::path::Path;

impl Session {
    fn observe_bytes(
        &mut self,
        id: &str,
        instance: u64,
        revision: u64,
        bookmark: Uuid,
        expected_hash: &str,
        bytes: Option<Vec<u8>>,
    ) -> Result<ImageLinkInventory, SessionError> {
        self.observe_image_link(
            id,
            instance,
            revision,
            bookmark,
            expected_hash,
            LinkObservation::prepare(expected_hash, bytes)?,
        )
    }
}

fn create() -> (Session, String, String) {
    let mut s = Session::new("Linked");
    let page = s
        .add_page(serde_json::from_value(json!({"size_pt":[400,500]})).unwrap())
        .unwrap()
        .id
        .to_string();
    let id = s.document_id().to_string();
    (s, id, page)
}
fn file(bookmark: Uuid, fmt: &str, size: [u32; 2], policy: ImagePortability) -> LinkedFile {
    LinkedFile::prepare(
        bookmark,
        if fmt == "PNG" {
            "hills.png"
        } else {
            "changed.jpg"
        }
        .into(),
        quadrants(fmt, size[0] as usize, size[1] as usize, &[]),
        policy,
    )
    .unwrap()
}
fn spec() -> ImageSpec {
    serde_json::from_value(
        json!({"path":"","crop_px":[1,1,4,2],"width_pt":120.0,"at_pt":[42.0,56.0]}),
    )
    .unwrap()
}
fn files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir.join("assets"))
        .unwrap()
        .map(|x| x.unwrap().file_name().to_string_lossy().into())
        .collect()
}
fn assert_version(package: &Path, expected: u64) {
    for name in ["project.json", "manifest.json"] {
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(package.join(name)).unwrap()).unwrap();
        assert_eq!(value["schema_version"], expected);
    }
}

#[test]
fn linked_preflight_tracks_real_sources_across_reopen_without_changing_history() {
    use crate::{FindingCode, FindingSeverity, FindingTarget, PreflightFinding, PreflightRequest};
    use carto_core::art::image::ImagePortability::Permitted;
    let (mut session, document, page) = create();
    let policy = carto_core::measurement::MeasurementPolicy {
        tolerance_m: 0.1,
        ..Default::default()
    };
    session
        .set_measurement_policy(session.revision(), policy.clone())
        .unwrap();
    let request: PreflightRequest = serde_json::from_value(json!({"profile":"proof"})).unwrap();
    let grant = Uuid::new_v4();
    let source = file(grant, "PNG", [8, 4], Permitted);
    let pixels = source.pixels.bytes.to_vec();
    let expected = source.link.last_hash.clone();
    let first = session
        .add_linked_image(&document, session.revision(), &page, spec(), source)
        .unwrap();
    let second = session
        .add_linked_image(
            &document,
            session.revision(),
            &page,
            spec(),
            file(grant, "PNG", [8, 4], Permitted),
        )
        .unwrap();
    let damage = |s: &Session| -> Vec<PreflightFinding> {
        s.preflight_snapshot()
            .run(&request)
            .unwrap()
            .findings
            .into_iter()
            .filter(|f| f.code == FindingCode::Asset)
            .collect()
    };
    assert!(damage(&session).is_empty());
    let folder = tempfile::tempdir().unwrap();
    let package = folder.path().join("Survey.bcarto");
    session.save_package(&package).unwrap();
    let mut session = Session::open_package(&package).unwrap();
    let revision = session.revision();
    let instance = session.terrain_instance();
    let initial_json = session.project_json().unwrap();
    let check = |s: &Session, reason: &str, preview: bool| {
        let findings = damage(s);
        assert_eq!(findings.len(), 2);
        for (finding, art) in findings.iter().zip([first.node.id, second.node.id]) {
            assert_eq!(finding.severity, FindingSeverity::Error);
            assert_eq!(
                finding.target,
                FindingTarget::Artwork {
                    page_id: page.parse().unwrap(),
                    art_id: art
                }
            );
            assert_eq!(finding.evidence["reason"], reason);
            assert_eq!(finding.evidence["source_kind"], "linked");
            assert_eq!(finding.evidence["source_name"], "hills.png");
            assert_eq!(finding.evidence["bookmark"], json!(grant));
            assert_eq!(finding.evidence["expected_sha256"], expected);
            assert_eq!(finding.evidence["preview_available"], preview);
            assert_eq!(finding.remedies[0].operation_id, "asset.link.list");
            assert_eq!(finding.remedies[0].expected_revision, Some(revision));
        }
    };
    check(&session, "unverified", false);
    session
        .observe_bytes(&document, instance, revision, grant, &expected, None)
        .unwrap();
    check(&session, "missing", false);
    session
        .observe_bytes(
            &document,
            instance,
            revision,
            grant,
            &expected,
            Some(pixels),
        )
        .unwrap();
    let available = session.preflight_snapshot();
    let basis = available.basis();
    basis.verify(&session).unwrap();
    let changed = file(grant, "JPEG", [8, 4], Permitted);
    let changed_hash = changed.link.last_hash.clone();
    session
        .observe_bytes(
            &document,
            instance,
            revision,
            grant,
            &expected,
            Some(changed.pixels.bytes.to_vec()),
        )
        .unwrap();
    assert!(basis.verify(&session).is_err());
    assert!(
        !available
            .run(&request)
            .unwrap()
            .findings
            .iter()
            .any(|f| f.code == FindingCode::Asset)
    );
    check(&session, "changed", true);
    assert_eq!(
        damage(&session)[0].evidence["observed_sha256"],
        changed_hash
    );
    session
        .observe_bytes(&document, instance, revision, grant, &expected, None)
        .unwrap();
    check(&session, "missing", true);
    assert_eq!(session.project_json().unwrap(), initial_json);
    assert_eq!(session.revision(), revision);
    let replacement = Uuid::new_v4();
    session
        .relink_image(
            &document,
            revision,
            grant,
            file(replacement, "JPEG", [8, 4], Permitted),
        )
        .unwrap();
    assert!(damage(&session).is_empty());
    session.undo().unwrap();
    assert_eq!(damage(&session).len(), 2);
    session.redo().unwrap();
    assert!(damage(&session).is_empty());
    session
        .embed_image_link(&document, session.revision(), replacement)
        .unwrap();
    session.save_package(&package).unwrap();
    assert_version(&package, 9);
    let embedded = Session::open_package(&package).unwrap();
    assert_eq!(embedded.project().measurement_policy, Some(policy));
    assert!(damage(&embedded).is_empty());
    session.undo().unwrap();
    assert_eq!(session.project().schema_version, 10);
}

#[test]
fn embedding_the_last_link_preserves_the_surface_recipe_and_reader() {
    let (mut session, document, page) = create();
    let mut terrain = carto_core::Layer::group("Swan Range relief", vec![]);
    let terrain_id = terrain.id;
    let source = carto_core::LayerSource::TerrainSurfaceV1 {
        recipe: carto_core::TerrainSurfaceRecipe {
            source_layer: carto_core::LayerId::new(),
            azimuth_deg: 315.,
            altitude_deg: 45.,
            z_factor: 1.,
            fill_small_voids: false,
            contour_interval_m: 10.,
        },
    };
    terrain.source = Some(source.clone());
    session.project.attach(None, 0, terrain).unwrap();
    let bookmark = Uuid::new_v4();
    session
        .add_linked_image(
            &document,
            session.revision(),
            &page,
            spec(),
            file(bookmark, "PNG", [8, 4], ImagePortability::Permitted),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Relief and image.bcarto");
    session.save_package(&package).unwrap();
    assert_version(&package, 10);
    session
        .embed_image_link(&document, session.revision(), bookmark)
        .unwrap();
    session.save_package(&package).unwrap();
    assert_version(&package, 8);
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(
        reopened
            .project()
            .layer(terrain_id)
            .unwrap()
            .source
            .as_ref(),
        Some(&source)
    );
    assert!(reopened.image_links().links.is_empty());
}

#[test]
fn embedding_the_last_link_preserves_saved_visibility_and_its_minimum_reader() {
    let (mut session, id, page) = create();
    let bookmark = Uuid::new_v4();
    session
        .add_linked_image(
            &id,
            session.revision(),
            &page,
            spec(),
            file(bookmark, "PNG", [8, 4], ImagePortability::Permitted),
        )
        .unwrap();
    let assumptions = crate::visibility::VisibilityAssumptions {
        observer_height_m: None,
        target_height_m: 0.,
        max_distance_m: 30_000.,
        curvature_coefficient: 0.85714,
    };
    session
        .set_visibility_settings(assumptions, session.revision())
        .unwrap();
    let visibility = session.project().visibility.clone().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Both.bcarto");
    session.save_package(&package).unwrap();
    assert_version(&package, 10);
    session
        .embed_image_link(&id, session.revision(), bookmark)
        .unwrap();
    session.save_package(&package).unwrap();
    assert_version(&package, 7);
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.project().visibility.as_ref(), Some(&visibility));
    session.undo().unwrap().unwrap();
    session.save_package(&package).unwrap();
    assert_version(&package, 10);
}

#[test]
fn linked_images_preserve_placement_and_undo_without_packaging_transient_bytes() {
    use ImagePortability::Permitted;
    let (mut s, id, page) = create();
    let book = Uuid::new_v4();
    let a = s
        .add_linked_image(
            &id,
            s.revision(),
            &page,
            spec(),
            file(book, "PNG", [8, 4], Permitted),
        )
        .unwrap();
    s.add_linked_image(
        &id,
        s.revision(),
        &page,
        spec(),
        file(book, "PNG", [8, 4], Permitted),
    )
    .unwrap();
    let info = s.image_get(&a.node.id.to_string()).unwrap();
    let inv = s.image_links();
    let old = &inv.links[0];
    assert_eq!(old.users.len(), 2);
    let png = file(book, "PNG", [8, 4], Permitted).pixels.bytes.to_vec();
    let jpg = file(book, "JPEG", [8, 4], Permitted).pixels.bytes.to_vec();
    assert!(
        s.observe_bytes(
            &id,
            inv.instance + 1,
            s.revision(),
            book,
            &old.last_hash,
            Some(png.clone())
        )
        .is_err()
    );
    assert!(
        s.observe_bytes(&id, inv.instance, s.revision(), book, "wrong", None)
            .is_err()
    );
    let update = s
        .observe_bytes(
            &id,
            inv.instance,
            s.revision(),
            book,
            &old.last_hash,
            Some(jpg.clone()),
        )
        .unwrap();
    assert_eq!(update.links[0].status, LinkStatus::Changed);
    assert_eq!(update.revision, inv.revision);
    assert_eq!(&*s.assets.image_asset(&a.node.kind).unwrap().bytes, png);
    assert!(s.embed_image_link(&id, s.revision(), book).is_err());
    let new = Uuid::new_v4();
    assert!(
        s.relink_image(
            &id,
            s.revision(),
            book,
            file(new, "JPEG", [1, 2], Permitted)
        )
        .is_err()
    );
    assert_eq!(s.revision(), inv.revision);
    let revision = s.revision();
    let higher_resolution = file(new, "JPEG", [16, 12], Permitted);
    let expected_pixels = higher_resolution.pixels.bytes.clone();
    s.relink_image(&id, revision, book, higher_resolution)
        .unwrap();
    assert_eq!(s.revision(), revision + 1);
    let record = s.image_get(&a.node.id.to_string()).unwrap();
    assert_eq!(record.image.crop_px, [2., 3., 8., 6.]);
    assert_eq!(record.image.page_transform, info.image.page_transform);
    assert_eq!(record.image.size_pt, info.image.size_pt);
    assert_eq!(
        &*s.assets
            .image_asset(&record.record.node.kind)
            .unwrap()
            .bytes,
        &*expected_pixels
    );
    assert!(
        s.observe_bytes(&id, inv.instance, inv.revision, book, &old.last_hash, None)
            .is_err()
    );
    s.undo().unwrap().unwrap();
    assert_eq!(s.image_get(&a.node.id.to_string()).unwrap(), info);
    s.observe_bytes(&id, inv.instance, s.revision(), book, &old.last_hash, None)
        .unwrap();
    assert_eq!(s.image_links().links[0].status, LinkStatus::Missing);
    s.unverify_image_link(&id, inv.instance, s.revision(), book, &old.last_hash)
        .unwrap();
    assert_eq!(s.image_links().links[0].status, LinkStatus::Unverified);
    assert!(s.assets.image_asset(&a.node.kind).is_none());
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("work.bcarto");
    s.save_package(&pkg).unwrap();
    assert!(files(&pkg).is_empty());
    assert_version(&pkg, 10);
    let mut forged: serde_json::Value =
        serde_json::from_slice(&std::fs::read(pkg.join("project.json")).unwrap()).unwrap();
    for wrong in [6, 99] {
        forged["schema_version"] = wrong.into();
        assert!(Project::from_json(&forged.to_string()).is_err());
    }
    forged["schema_version"] = 10.into();
    for image in forged["pages"][0]["items"].as_array_mut().unwrap() {
        image["kind"]["source_name"] = "/elsewhere/private.png".into();
    }
    assert!(Project::from_json(&forged.to_string()).is_err());
    let reopened = Session::open_package(&pkg).unwrap();
    assert_eq!(
        reopened.image_links().links[0].status,
        LinkStatus::Unverified
    );
    s.observe_bytes(
        &id,
        inv.instance,
        s.revision(),
        book,
        &old.last_hash,
        Some(png),
    )
    .unwrap();
    s.embed_image_link(&id, s.revision(), book).unwrap();
    s.save_package(&pkg).unwrap();
    assert_eq!(files(&pkg).len(), 1);
    assert_version(&pkg, 6);
    s.undo().unwrap().unwrap();
    s.save_package(&pkg).unwrap();
    assert!(
        files(&pkg).is_empty(),
        "saved old embed must not reappear from original package on Undo"
    );
    s.redo().unwrap().unwrap();
    s.save_package(&pkg).unwrap();
    assert_eq!(files(&pkg).len(), 1);
    s.undo().unwrap();
    s.undo().unwrap();
    s.undo().unwrap();
    s.save_package(&pkg).unwrap();
    assert!(s.image_links().links.is_empty() && files(&pkg).is_empty());
}
#[test]
fn portable_images_reopen_without_grants_and_refuse_restricted_sources() {
    let (mut s, id, page) = create();
    let book = Uuid::new_v4();
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("portable.bcarto");
    let art = s
        .add_linked_image(
            &id,
            s.revision(),
            &page,
            spec(),
            file(book, "PNG", [8, 4], ImagePortability::Restricted),
        )
        .unwrap();
    assert!(s.snapshot_portable_package(&id, s.revision()).is_err());
    assert!(s.embed_image_link(&id, s.revision(), book).is_err());
    s.relink_image(
        &id,
        s.revision(),
        book,
        file(book, "PNG", [8, 4], ImagePortability::Permitted),
    )
    .unwrap();
    let rev = s.revision();
    let prep = s
        .snapshot_portable_package(&id, rev)
        .unwrap()
        .prepare()
        .unwrap();
    let inv = s.image_links();
    s.observe_bytes(&id, inv.instance, rev, book, &inv.links[0].last_hash, None)
        .unwrap();
    assert!(s.complete_package_write(prep).is_err());
    assert!(!pkg.exists());
    let bytes = file(book, "PNG", [8, 4], ImagePortability::Permitted)
        .pixels
        .bytes
        .to_vec();
    s.observe_bytes(
        &id,
        inv.instance,
        rev,
        book,
        &inv.links[0].last_hash,
        Some(bytes.clone()),
    )
    .unwrap();
    let prep = s
        .snapshot_portable_package(&id, rev)
        .unwrap()
        .prepare()
        .unwrap();
    let contents = s.complete_package_write(prep).unwrap();
    contents.write_portable_new(&pkg).unwrap();
    assert!(contents.write_portable_new(&pkg).is_err());
    assert_eq!(s.image_links().links.len(), 1);
    assert_eq!(s.revision(), rev);
    assert_version(&pkg, 6);
    let offline = Session::open_package(&pkg).unwrap();
    assert!(offline.image_links().links.is_empty());
    assert_ne!(s.document_id(), offline.document_id());
    assert_eq!(Some(s.document_id()), offline.project.parent_document_id);
    let render = |session: &Session, name: &str| {
        let path = dir.path().join(name);
        session
            .export_page(
                &page,
                &path,
                &crate::PageExportOptions {
                    dpi: 72.0,
                    ..Default::default()
                },
                crate::JobRequest::default(),
                &mut |_| true,
            )
            .unwrap();
        let mut reader =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
                .read_info()
                .unwrap();
        let mut image = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut image).unwrap();
        let index = (60 * info.width as usize + 50) * info.color_type.samples();
        assert_eq!(
            &image[index..index + 3],
            &[255, 0, 0],
            "top-left source quadrant inside the placed crop"
        );
        image
    };
    assert_eq!(render(&s, "linked.png"), render(&offline, "offline.png"));
    let obj = offline.art_get(&art.node.id.to_string()).unwrap();
    assert_eq!(
        &*offline.assets.image_asset(&obj.node.kind).unwrap().bytes,
        bytes
    );
    assert_eq!(
        offline
            .image_get(&art.node.id.to_string())
            .unwrap()
            .image
            .crop_px,
        [1., 1., 4., 2.]
    );
}

#[test]
fn link_restrictions_and_shared_locks_are_atomic() {
    use ImagePortability::{Restricted, Unknown};
    let (mut session, id, page) = create();
    let bookmark = Uuid::new_v4();
    let first = session
        .add_linked_image(
            &id,
            session.revision(),
            &page,
            spec(),
            file(bookmark, "PNG", [8, 4], Restricted),
        )
        .unwrap();
    let second = session
        .add_linked_image(
            &id,
            session.revision(),
            &page,
            spec(),
            file(bookmark, "PNG", [8, 4], Restricted),
        )
        .unwrap();
    session
        .set_art_locked(&second.node.id.to_string(), true)
        .unwrap();
    let before = session.project_json().unwrap();
    assert!(
        session
            .relink_image(
                &id,
                session.revision(),
                bookmark,
                file(Uuid::new_v4(), "JPEG", [8, 4], Unknown)
            )
            .is_err()
    );
    assert_eq!(session.project_json().unwrap(), before);
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("restricted.bcarto");
    session.save_package(&pkg).unwrap();
    assert!(files(&pkg).is_empty());
    let mut away = Session::open_package(&pkg).unwrap();
    let mut shadow = carto_core::Assets::new();
    shadow
        .insert("hills.png", quadrants("PNG", 8, 4, &[]))
        .unwrap();
    away.assets = shadow;
    assert!(
        away.assets.image_asset(&first.node.kind).is_none(),
        "a matching package name is not authority to resolve a link"
    );
    assert!(
        away.snapshot_portable_package(&id, away.revision())
            .is_err()
    );
    session.undo().unwrap();
    session.undo().unwrap();
    session.undo().unwrap();
    session.save_package(&pkg).unwrap();
    assert!(files(&pkg).is_empty());
    assert_version(&pkg, 6);
}

#[test]
fn portable_package_identifies_external_layers_and_restricted_artwork_together() {
    let (mut session, id, page) = create();
    session
        .add_linked_image(
            &id,
            session.revision(),
            &page,
            spec(),
            file(Uuid::new_v4(), "PNG", [8, 4], ImagePortability::Restricted),
        )
        .unwrap();
    session
        .add_tile_layer(crate::TileLayerSpec {
            name: "Regional basemap".into(),
            url: "https://tiles.example.invalid/{z}/{x}/{y}.png".into(),
            min_zoom: 0,
            max_zoom: 12,
            tile_size: 256,
            subdomains: vec![],
            attribution: None,
        })
        .unwrap();
    let before = session.project_json().unwrap();
    let error = session
        .snapshot_portable_package(&id, session.revision())
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("Regional basemap")
            && error.contains("hills.png")
            && error.contains("Restricted"),
        "{error}"
    );
    assert_eq!(session.project_json().unwrap(), before);
    let dir = tempfile::tempdir().unwrap();
    session
        .save_package(&dir.path().join("working.bcarto"))
        .unwrap();
}

#[test]
fn linked_image_observation_refuses_a_corrupt_matching_pixel_stream() {
    let mut damaged = quadrants("PNG", 8, 4, &[]);
    let idat = damaged
        .windows(4)
        .position(|bytes| bytes == b"IDAT")
        .unwrap();
    damaged[idat + 4] ^= 0xff;
    let digest = sha256_hex(&damaged);
    assert!(LinkObservation::prepare(&digest, Some(damaged)).is_err());
}

#[test]
fn locked_document_refuses_place_relink_and_embed_without_changing_assets_or_undo() {
    use ImagePortability::Permitted;
    let (mut s, id, page) = create();
    let book = Uuid::new_v4();
    for _ in 0..2 {
        s.add_linked_image(
            &id,
            s.revision(),
            &page,
            spec(),
            file(book, "PNG", [8, 4], Permitted),
        )
        .unwrap();
    }
    s.set_terrain_edit_permission(false);
    let revision = s.revision();
    let project = s.project_json().unwrap();
    let inv = s.image_links();
    let undo = s.history.undo_step_id();
    let assets = s.assets.clone();
    assert!(
        s.add_linked_image(
            &id,
            revision,
            &page,
            spec(),
            file(Uuid::new_v4(), "PNG", [8, 4], Permitted)
        )
        .is_err()
    );
    assert!(
        s.relink_image(
            &id,
            revision,
            book,
            file(Uuid::new_v4(), "JPEG", [8, 4], Permitted)
        )
        .is_err()
    );
    assert!(s.embed_image_link(&id, revision, book).is_err());
    assert_eq!(s.revision(), revision);
    assert_eq!(s.history.undo_step_id(), undo);
    assert_eq!(s.project_json().unwrap(), project);
    assert_eq!(s.image_links(), inv);
    assert!(s.assets.same(&assets));
}

#[test]
fn portable_private_candidate_is_discarded_when_source_observations_change_at_publication() {
    let (mut s, id, page) = create();
    let book = Uuid::new_v4();
    s.add_linked_image(
        &id,
        s.revision(),
        &page,
        spec(),
        file(book, "PNG", [8, 4], ImagePortability::Permitted),
    )
    .unwrap();
    let inv = s.image_links();
    let undo = s.history.undo_step_id();
    let prep = s
        .snapshot_portable_package(&id, inv.revision)
        .unwrap()
        .prepare()
        .unwrap();
    let contents = s.complete_package_write(prep).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("portable.bcarto");
    let result = contents.write_portable_new_checked(&dest, || {
        s.unverify_image_link(
            &id,
            inv.instance,
            inv.revision,
            book,
            &inv.links[0].last_hash,
        )?;
        contents.check_portable_origin(&s)
    });
    assert!(result.is_err());
    assert!(!dest.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert_eq!(s.history.undo_step_id(), undo);
    assert_eq!(s.revision(), inv.revision);
}
