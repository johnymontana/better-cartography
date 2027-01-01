use super::*;
fn inputs() -> Vec<PlaceText> {
    use PlaceFormat::*;
    [
        (
            GeonamesAliases,
            include_str!("../../../../../testdata/gazetteer/aliases.txt"),
        ),
        (
            Gnis,
            include_str!("../../../../../testdata/gazetteer/gnis.txt"),
        ),
        (
            Geonames,
            include_str!("../../../../../testdata/gazetteer/geonames.txt"),
        ),
    ]
    .into_iter()
    .map(|(format, text)| PlaceText {
        format,
        text: text.into(),
        edition: "2026-11-02".into(),
    })
    .collect()
}

fn query(index: &PlaceIndex, text: &str) -> PlacePage {
    index
        .query(
            &PlaceQuery {
                text: text.into(),
                ..Default::default()
            },
            "review".into(),
            &BTreeMap::new(),
        )
        .unwrap()
}

#[test]
fn places_keep_publisher_names_separate_from_search_and_labels() {
    let index = PlaceIndex::build(&inputs()).unwrap();
    let page = query(&index, "springfield");
    assert_eq!(page.total, 2);
    assert_eq!(page.hits[0].candidate.source_id, "gnis:1001");
    assert_eq!(
        page.hits[1].candidate.revision.as_deref(),
        Some("2026-08-29")
    );
    assert_eq!(page.hits[0].matched.status, "official");
    assert_eq!(
        query(&index, "Beacon Hill").hits[0].matched.status,
        "historical"
    );
    for text in ["MUNCHEN", "Mu\u{308}nchen", "munich", "慕尼黑", "monachium"] {
        let hit = &query(&index, text).hits[0];
        assert_eq!(hit.title, "München");
        assert_eq!(hit.candidate.source_id, "geonames:1001");
        assert!(hit.credit.contains("CC BY 4.0"));
    }
    let name = &query(&index, "慕尼黑").hits[0].matched;
    assert_eq!(name.script, "Han");
    assert_eq!(name.language.as_deref(), Some("zh"));
    let old = &query(&index, "Monachium").hits[0].matched;
    assert_eq!(old.status, "historical");
    assert_eq!(old.used_to.as_deref(), Some("1500"));
    assert_eq!(query(&index, "https").total, 0);
    assert_eq!(
        query(&index, "München").hits[0].matched.language.as_deref(),
        Some("de")
    );
    assert_ne!(search_key("कल"), search_key("काल"));
}

#[test]
fn places_validate_before_replacing() {
    let mut extracts = inputs();
    extracts[2].edition = "2026-11-01".into();
    assert!(PlaceIndex::build(&extracts).is_err());
    assert!(PlaceIndex::build(&inputs()[..1]).is_err());
    for (from, to) in [("1002", "1001"), ("37.0", "NaN"), ("2026", "2026/05")] {
        let mut items = inputs();
        items[1].text = items[1].text.replace(from, to);
        assert!(PlaceIndex::build(&items).is_err());
    }
    let mut items = inputs();
    items[2].text = include_str!("../../../../../testdata/gazetteer/refused.txt").into();
    assert!(PlaceIndex::build(&items).is_err());
}

#[test]
fn places_reject_duplicate_indexed_alias_ids_across_extracts_and_places() {
    let duplicate = |items: &[PlaceText]| {
        assert!(matches!(
            PlaceIndex::build(items),
            Err(message) if message.contains("Duplicate GeoNames alternate name ID")
        ));
    };
    let mut items = inputs();
    items.push(inputs().remove(0));
    duplicate(&items);

    let mut items = inputs();
    let another = items[2].text.replace("1001", "1002");
    items[2].text.push_str(&another);
    items[0]
        .text
        .push_str("8002\t1002\tde\tMonachium\t1\t\t\t\t\t\n");
    duplicate(&items);

    // An unindexed external link cannot suppress a valid spelling.
    let mut items = inputs();
    items[0].text = items[0].text.replace("8004", "8002");
    let index = PlaceIndex::build(&items).unwrap();
    assert_eq!(
        query(&index, "Monachium").hits[0].matched.status,
        "historical"
    );
}

#[test]
fn places_filter_before_stable_paging() {
    let mut items = inputs();
    let line = items[1].text.lines().nth(1).unwrap().to_string();
    for i in 1..20 {
        items[1].text.push_str(&format!(
            "{}\n",
            line.replace("1002", &format!("2{i}"))
                .replace("Springfield", "Springfield Bay")
        ));
    }
    let index = PlaceIndex::build(&items).unwrap();
    let first = query(&index, "Springfield");
    assert_eq!(first.hits.len(), PAGE);
    assert_eq!(first.hits[1].title, "Springfield");
    let mut q = PlaceQuery {
        text: "Springfield".into(),
        offset: 10,
        ..Default::default()
    };
    let next = index.query(&q, "review".into(), &BTreeMap::new()).unwrap();
    assert_eq!(next.total, 21);
    assert!(next.hits.iter().all(|h| !first.hits.contains(h)));
    q.offset = 0;
    q.jurisdiction = Some("US · Illinois · River".into());
    q.edition = Some("2026-11-02".into());
    q.feature_class = Some("Populated Place".into());
    assert_eq!(
        index
            .query(&q, "review".into(), &BTreeMap::new())
            .unwrap()
            .total,
        1
    );
}

#[test]
fn places_page_ties_across_publishers_and_preserve_the_best_spelling() {
    let mut items = inputs();
    items[0].text = "8001\t1\ten\tSpringfield\t1\t\t\t\t\t\n".into();
    items[1].text = "feature_id|feature_name|feature_class|state_name|county_name|date_edited|prim_lat_dec|prim_long_dec\n".into();
    items[2].text.clear();
    let gnis = |id, name: &str| format!("{id}|{name}|P.PPL|Illinois|River|10/16/2025|39|-89\n");
    let geonames = |id, name: &str, aliases: &str| {
        format!(
            "{id}\t{name}\t{name}\t{aliases}\t39\t-89\tP\tPPL\tUS\t\tIllinois\tRiver\t\t\t5\t\t500\tAmerica/Chicago\t2026-10-01\n"
        )
    };
    // Equally ranked names in reverse input order, with the same numeric
    // IDs in both sources. The publisher-qualified ID decides the order.
    for id in (1001..=1011).rev() {
        items[1].text.push_str(&gnis(id, "Springfield"));
        items[2].text.push_str(&geonames(id, "Springfield", ""));
    }
    // An exact alias with several matching postings beats an accent-folded
    // exact title. Both beat a prefix, regardless of their IDs.
    items[2]
        .text
        .push_str(&geonames(1, "Grove", "Springfield Bay,Springfield"));
    items[1].text.push_str(&gnis(3, "Spríngfield"));
    items[1].text.push_str(&gnis(2, "Springfield Bay"));
    let index = PlaceIndex::build(&items).unwrap();
    let labels = BTreeMap::from([("geonames:1011".into(), "Local label".into())]);
    let mut expected = Vec::new();
    for source in ["geonames", "gnis"] {
        expected.extend((1001..=1011).map(|id| format!("{source}:{id}")));
    }
    let alias_offset = expected.len();
    expected.extend(["geonames:1", "gnis:3", "gnis:2"].map(String::from));
    let page_at = |offset| {
        index.query(
            &PlaceQuery {
                text: "Springfield".into(),
                offset,
                ..Default::default()
            },
            "review".into(),
            &labels,
        )
    };
    for offset in (0..=expected.len() + 1).chain([MAX_PLACES]) {
        let page = page_at(offset).unwrap();
        assert_eq!(page.total, expected.len());
        assert_eq!(page.offset, offset);
        assert!(
            page.hits
                .iter()
                .map(|h| &h.candidate.source_id)
                .eq(expected.iter().skip(offset).take(PAGE)),
            "offset {offset}"
        );
    }
    assert!(page_at(MAX_PLACES + 1).is_err());
    let second = page_at(PAGE).unwrap();
    assert_eq!(second.hits[0].manual_label.as_deref(), Some("Local label"));
    assert_eq!(second.hits[1].manual_label, None);
    let alias = &page_at(alias_offset).unwrap().hits[0];
    assert_eq!(alias.title, "Grove");
    assert_eq!(alias.matched.alternate_id.as_deref(), Some("8001"));
}

#[test]
fn places_stream_bounded_archives() {
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};
    let build = |files: &[&str]| {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for name in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"source bytes").unwrap();
        }
        let mut bytes = zip.finish().unwrap();
        bytes.set_position(0);
        bytes
    };
    assert_eq!(
        extract_text(
            build(&["Text/State.txt", "metadata.xml", "photo.jpg"]),
            true,
            12
        )
        .unwrap(),
        "source bytes"
    );
    for files in [
        ["a.txt", "b.txt"],
        ["../a.txt", "note.xml"],
        ["data.tsv", "other.bin"],
    ] {
        assert!(extract_text(build(&files), true, 50).is_err());
    }
    assert!(extract_text(build(&["a.txt"]), true, 11).is_err());
    assert!(extract_text(Cursor::new(b"bad\xff"), false, 100).is_err());
    assert!(extract_text(Cursor::new(b"large"), false, 4).is_err());
}

#[test]
#[ignore = "Requires an explicitly selected local USGS state archive"]
fn places_local_gnis_zip() {
    let source = std::fs::File::open(std::env::var_os("CARTO_GNIS_ZIP").unwrap()).unwrap();
    let text = extract_text(source, true, MAX_BYTES).unwrap();
    let index = PlaceIndex::build(&[PlaceText {
        format: PlaceFormat::Gnis,
        text,
        edition: "2026-11-02".into(),
    }])
    .unwrap();
    eprintln!("{} indexed GNIS places", index.records.len());
    assert!(!index.records.is_empty());
}

#[test]
fn places_projection_omits_labels_coordinates_and_untrusted_metadata() {
    let mut items = inputs();
    items[1].text = items[1].text.replace("Missouri", "/Users/private");
    let index = PlaceIndex::build(&items).unwrap();
    let mut page = query(&index, "Springfield");
    page.hits[0].manual_label = Some("Personal wording".into());
    let json = serde_json::to_string(&page.candidates()).unwrap();
    assert!(json.contains("gnis:1001") && json.contains("Illinois"));
    for sensitive in [
        "/Users",
        "Personal",
        "latitude",
        "Springfield",
        "sha256",
        "review",
    ] {
        assert!(!json.contains(sensitive));
    }
}
