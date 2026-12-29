use super::*;
use serde_json::json;

const OGC: &str = include_str!("../../../../../../testdata/catalog-directory/records-fixture.json");
const DCAT_JSON: &str =
    include_str!("../../../../../../testdata/catalog-directory/dcat-fixture.json");
const CACHE: &str =
    include_str!("../../../../../../testdata/catalog-directory/public-catalog-v1.json");

fn query(p: Portal) -> DirectoryQuery {
    DirectoryQuery {
        terms: "trails".into(),
        portals: vec![p],
        bounds: None,
    }
}

#[test]
fn directory_feeds_preserve_locales_identity_and_rights_and_only_save_metadata() {
    let native: Cache = serde_json::from_str(CACHE).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.json");
    let cancel = AtomicBool::new(false);
    for (p, raw, endpoint) in [
        (
            Portal::OgcRecords,
            OGC,
            "https://demo.pygeoapi.io/master/collections/dutch-metadata/items?f=json&limit=12",
        ),
        (
            Portal::Dcat,
            DCAT_JSON,
            "https://data.gov.ie/catalog.jsonld?page=1",
        ),
    ] {
        let calls = std::sync::Mutex::new(vec![]);
        let q = query(p);
        let page = search_at(&path, &q, 0, &cancel, |url| {
            calls.lock().unwrap().push(url.to_owned());
            Ok(raw.as_bytes().to_vec())
        })
        .unwrap()
        .pages
        .remove(0);
        assert_eq!(page.state, DirectoryState::Fresh);
        assert_eq!(page.records.len(), 1);
        let mut r = page.records[0].clone();
        let expected = native.records.iter().find(|r| r.portal == p).unwrap();
        r.retrieved_at = expected.retrieved_at;
        assert_eq!(&r, expected);
        assert_eq!(r.languages.len(), 2);
        assert!(r.matches(if p == Portal::Dcat {
            "Conairí"
        } else {
            "Wandelpaden"
        }));
        let file = &r.distributions[0];
        assert_eq!(file.kind, DistributionKind::File);
        assert_eq!(file.access, Some(DistributionAccess::ExternalReview));
        let service = r
            .distributions
            .iter()
            .find(|d| d.kind == DistributionKind::Service)
            .unwrap();
        assert_ne!(file.id, service.id);
        if p == Portal::Dcat {
            assert_eq!(file.terms.as_deref(), Some("CC BY 4.0"));
            assert_eq!(service.terms, None);
            assert_eq!(service.publisher_id.as_deref(), Some("greenway-maps"));
        } else {
            assert_eq!(file.hosts.len(), 2);
            assert_eq!(
                r.distributions[1].access,
                Some(DistributionAccess::Unsupported)
            );
            assert!(r.description.is_none());
        }
        mark(&path, &file.id, true).unwrap();
        let saved = cached(&read(&path).unwrap(), &q, p, now() + FRESH + 1, 0, true);
        assert_eq!(saved.state, DirectoryState::Stale);
        assert_eq!(saved.records[0].id, r.id);
        assert_eq!(saved.records[0].distributions.len(), 1);
        assert_eq!(saved.records[0].distributions[0].id, file.id);
        let unavailable =
            search_at(&path, &q, 0, &cancel, |_| Err("Temporarily unavailable")).unwrap();
        assert_eq!(unavailable.pages[0].state, DirectoryState::Stale);
        assert_eq!(*calls.lock().unwrap(), [endpoint]);
        let wire = std::fs::read_to_string(&path).unwrap();
        for forbidden in ["https:", "never-echo", "<script>", "bad.invalid"] {
            assert!(!wire.contains(forbidden));
        }
    }
}

#[test]
fn directory_feed_refresh_keeps_superseded_licence_only_in_stale_bookmarks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.json");
    let q = query(Portal::Dcat);
    let cancel = AtomicBool::new(false);
    let refresh = |body: &str| {
        search_at(&path, &q, 0, &cancel, |_| Ok(body.as_bytes().to_vec()))
            .unwrap()
            .pages
            .remove(0)
    };
    let original = refresh(DCAT_JSON);
    let file = &original.records[0].distributions[0];
    mark(&path, &file.id, true).unwrap();

    let updated = refresh(&DCAT_JSON.replace("/licenses/by/", "/licenses/by-sa/"));
    assert_eq!(updated.state, DirectoryState::Fresh);
    let record = &updated.records[0];
    assert_eq!(record.id, original.records[0].id);
    assert_eq!(record.distributions.len(), 2);
    assert_eq!(
        record.distributions[0].terms.as_deref(),
        Some("CC BY-SA 4.0")
    );
    assert!(
        record
            .distributions
            .iter()
            .all(|d| !d.saved && d.id != file.id)
    );

    let saved = || cached(&read(&path).unwrap(), &q, Portal::Dcat, now(), 0, true);
    let stale = saved();
    assert_eq!(stale.state, DirectoryState::Stale);
    let bookmark = &stale.records[0].distributions[0];
    assert_eq!(bookmark.id, file.id);
    assert_eq!(bookmark.terms, file.terms);

    let restored = refresh(DCAT_JSON);
    assert!(restored.records[0].distributions[0].saved);
    assert_eq!(saved().state, DirectoryState::Cached);
}

#[test]
fn directory_feeds_follow_only_a_reviewed_forward_page_and_flag_truncation() {
    for (p, raw, next) in [
        (
            Portal::Dcat,
            DCAT_JSON,
            "https://data.gov.ie/catalog.jsonld?page=2",
        ),
        (
            Portal::OgcRecords,
            OGC,
            "https://demo.pygeoapi.io/master/collections/dutch-metadata/items?f=json&limit=12&offset=1",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let q = query(p);
        let cancel = AtomicBool::new(false);
        let first = search_at(&path, &q, 0, &cancel, |_| Ok(raw.as_bytes().to_vec())).unwrap();
        assert_eq!(first.pages[0].next, Some(1));
        let second = search_at(&path, &q, 1, &cancel, |url| {
            assert_eq!(url, next);
            Ok(raw
                .replace("trails-nl", "trails-new")
                .replace("greenways", "new-greenways")
                .into_bytes())
        })
        .unwrap();
        assert_eq!(second.pages[0].records.len(), 1);
        assert_eq!(second.pages[0].state, DirectoryState::Partial);
        assert_eq!(second.pages[0].next, None);
        assert!(search_at(&path, &q, 1, &cancel, |_| panic!()).is_err());
        let href = if p == Portal::Dcat {
            next
        } else {
            "?offset=1&limit=12&f=json"
        };
        for bad in [
            "https://other.example.org/?offset=1",
            "?offset=1&token=private",
            "?offset=0",
            "?page=1",
            "?page=3",
        ] {
            let altered = raw.replace(href, bad);
            let page = metadata::parse(&q, p, 0, altered.as_bytes(), 1).unwrap();
            assert_eq!(page.next, None);
            assert_eq!(page.state, DirectoryState::Partial);
        }
        let mut no_matches = query(p);
        no_matches.terms = "nothing".into();
        let empty = metadata::parse(&no_matches, p, 0, raw.as_bytes(), 1).unwrap();
        assert_eq!(empty.state, DirectoryState::Empty);
    }
}

#[test]
fn directory_feeds_refuse_unsupported_formats_oversize_and_unreviewed_disclosures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.json");
    let cancel = AtomicBool::new(false);
    for p in [Portal::OgcRecords, Portal::Dcat] {
        let mut q = query(p);
        for header in [
            None,
            Some("text/html"),
            Some("image/png"),
            Some("application/jsonp"),
        ] {
            assert!(check_media(p, header).is_err());
        }
        assert!(
            check_media(
                p,
                Some(if p == Portal::Dcat {
                    "application/ld+json; charset=utf-8"
                } else {
                    "application/geo+json"
                })
            )
            .is_ok()
        );
        let unsupported = search_at(&path, &q, 0, &cancel, |_| Ok(b"{}".to_vec())).unwrap();
        assert_eq!(unsupported.pages[0].state, DirectoryState::Unsupported);
        let over = search_at(&path, &q, 0, &cancel, |_| Ok(vec![1; REQUEST_BYTES + 1])).unwrap();
        assert_eq!(over.pages[0].state, DirectoryState::Unavailable);
        q.bounds =
            Some(serde_json::from_value(json!({"west":-1,"east":1,"south":-1,"north":1})).unwrap());
        assert!(search_at(&path, &q, 0, &cancel, |_| panic!()).is_err());
        assert!(!path.exists());
    }
}

#[test]
fn directory_feeds_distinguish_unidentified_mirrors_and_refuse_ambiguous_nodes() {
    let q = query(Portal::OgcRecords);
    let no_ids = OGC.replace("\"id\": \"coast-download\",", "");
    let page = metadata::parse(&q, Portal::OgcRecords, 0, no_ids.as_bytes(), 1).unwrap();
    assert_eq!(page.records[0].distributions.len(), 4);
    let mut d: Vec<Value> = serde_json::from_str(DCAT_JSON).unwrap();
    let linked = json!({"@graph": d, "@context": "https://other.example.org/context.jsonld"});
    assert!(
        metadata::parse(
            &query(Portal::Dcat),
            Portal::Dcat,
            0,
            &serde_json::to_vec(&linked).unwrap(),
            1
        )
        .is_err()
    );
    d.push(d[3].clone());
    assert!(
        metadata::parse(
            &query(Portal::Dcat),
            Portal::Dcat,
            0,
            &serde_json::to_vec(&d).unwrap(),
            1
        )
        .is_err()
    );
}

#[test]
fn directory_feeds_keep_records_but_stop_on_inconsistent_page_counts() {
    for (p, source) in [
        (
            Portal::OgcRecords,
            OGC.replace("numberMatched\": 2", "numberMatched\": 0"),
        ),
        (
            Portal::OgcRecords,
            OGC.replace("numberMatched", "numberReturned"),
        ),
        (
            Portal::Dcat,
            DCAT_JSON.replace("@value\": 2", "@value\": 1"),
        ),
    ] {
        let page = metadata::parse(&query(p), p, 0, source.as_bytes(), 1).unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.next, None);
        assert_eq!(page.state, DirectoryState::Partial);
    }
}
