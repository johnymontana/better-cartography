//! 3DEP 1 m project search. Only this user-authorized search reads FGDC
//! sidecars. Derive them under the descriptor's own prefix, never from a
//! link inside a provider document. No TIFF is opened before Add.

use std::collections::{BTreeMap, BTreeSet};

use carto_catalog::{
    ElevationCandidate, GeographicBounds, PROJECT_HALO, PROJECT_MAX_PIXELS, PROJECT_PRIORITY,
    PROJECT_TILE_SIDE, ProjectFootprint, SurveyChoice, SurveyTile, USGS_MAX_TILES,
};
use carto_core::Bbox;

use crate::SessionError;
use crate::catalog_service::{Fetch, invalid, sha256_hex};

/// Outward-snapped pixel edges, excluding the 6 m border.
pub(crate) struct Window {
    pub west: i32,
    pub south: i32,
    pub east: i32,
    pub north: i32,
}

impl Window {
    pub fn for_area(area: &GeographicBounds, crs: &str) -> Result<Self, &'static str> {
        let rect = Bbox::new(area.west, area.south, area.east, area.north);
        let mapped = crate::acquisition::project_envelope(rect, "EPSG:4326", crs)
            .ok_or("The area cannot be projected to this survey grid")?;
        if mapped.min_x < 0.0
            || mapped.max_x >= 1_000_000.0
            || mapped.min_y < 0.0
            || mapped.max_y >= 10_000_000.0
        {
            return Err("The area is outside this survey's UTM grid");
        }
        let window = Self {
            west: mapped.min_x.floor() as i32,
            south: mapped.min_y.floor() as i32,
            east: mapped.max_x.ceil() as i32,
            north: mapped.max_y.ceil() as i32,
        };
        let halo = window.with_halo();
        if (halo.east - halo.west) as u64 * (halo.north - halo.south) as u64 > PROJECT_MAX_PIXELS {
            return Err(
                "This 1 m window including its halo exceeds 16,777,216 cells. Choose a smaller area or usgs.3dep-13as",
            );
        }
        Ok(window)
    }

    pub fn with_halo(&self) -> Self {
        Self {
            west: self.west - PROJECT_HALO,
            south: self.south - PROJECT_HALO,
            east: self.east + PROJECT_HALO,
            north: self.north + PROJECT_HALO,
        }
    }

    fn gaps(&self, cells: &BTreeSet<(u16, u16)>) -> Vec<String> {
        let mut gaps = Vec::new();
        for x in self.west / PROJECT_TILE_SIDE..=(self.east - 1) / PROJECT_TILE_SIDE {
            for y in
                (self.south / PROJECT_TILE_SIDE + 1)..=((self.north - 1) / PROJECT_TILE_SIDE + 1)
            {
                if !cells.contains(&(x as u16, y as u16)) {
                    gaps.push(format!("x{x}y{y}"));
                }
            }
        }
        gaps
    }
}

fn date(s: &str) -> Option<String> {
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..]);
    carto_catalog::valid_survey_date(&value).then_some(value)
}

// Node::text() alone would accept the leading part of a mixed declaration.
fn plain_text<'a>(node: roxmltree::Node<'a, '_>) -> Option<&'a str> {
    let text = node.first_child()?;
    if !text.is_text() || text.next_sibling().is_some() {
        return None;
    }
    text.text().map(str::trim).filter(|s| !s.is_empty())
}

/// The Boulder records declare heights in the standard USGS abstract only.
/// If FGDC also supplies a vertical definition it must independently agree.
fn check_heights(spref: roxmltree::Node<'_, '_>) -> Option<()> {
    fn group<'a, 'i>(
        node: roxmltree::Node<'a, 'i>,
        allowed: &[&str],
    ) -> Option<BTreeMap<&'i str, roxmltree::Node<'a, 'i>>> {
        let mut fields = BTreeMap::new();
        for child in node.children() {
            if child.is_comment() || (child.is_text() && child.text()?.trim().is_empty()) {
                continue;
            }
            let tag = child.tag_name();
            if tag.namespace().is_some()
                || !allowed.contains(&tag.name())
                || fields.insert(tag.name(), child).is_some()
            {
                return None;
            }
        }
        Some(fields)
    }

    let spatial = group(spref, &["horizsys", "vertdef"])?;
    let Some(&vertical) = spatial.get("vertdef") else {
        return Some(());
    };
    let definition = group(vertical, &["altsys"])?;
    let fields = group(
        *definition.get("altsys")?,
        &["altdatum", "altres", "altunits", "altenc"],
    )?;
    let mut values = BTreeMap::new();
    for (name, node) in fields {
        let value = plain_text(node)?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        values.insert(name, value.to_ascii_lowercase());
    }
    let datum = values.get("altdatum")?.as_str();
    let units = values.get("altunits")?.as_str();
    (matches!(
        datum,
        "navd88"
            | "navd 88"
            | "north american vertical datum of 1988"
            | "north american vertical datum of 1988 (navd88)"
            | "north american vertical datum of 1988 (navd 88)"
    ) && matches!(units, "m" | "meter" | "meters" | "metre" | "metres"))
    .then_some(())
}

/// The full USGS abstract also discusses the horizontal grid and adjacent
/// products. Require its complete height sentence, never a fragment of a
/// negated or qualified statement. Refuse competing height declarations.
fn standard_heights(description: &str) -> bool {
    const DECLARATION: &str = "All bare earth elevation values are in meters and are referenced to the North American Vertical Datum of 1988 (NAVD88).";
    let mut found = false;
    for sentence in description.split_inclusive('.') {
        let sentence = sentence.trim();
        if sentence == DECLARATION && !found {
            found = true;
        } else {
            let lower = sentence.to_ascii_lowercase();
            if [
                "elevation values",
                "vertical datum",
                "navd",
                "ngvd",
                "feet",
                "ellipsoid",
            ]
            .iter()
            .any(|term| lower.contains(term))
            {
                return false;
            }
        }
    }
    found
}

fn parse_record(
    c: &ElevationCandidate,
    tile: ProjectFootprint,
    location: String,
    bytes: &[u8],
) -> Option<SurveyTile> {
    // USGS emits a link to the FGDC DTD. Remove that one declaration so
    // the parser can reject every other DTD, including internal entities.
    let text = std::str::from_utf8(bytes).ok()?.replacen(
        r#"<!DOCTYPE metadata SYSTEM "https://www.fgdc.gov/schemas/metadata/fgdc-std-001-1998.dtd">"#,
        "",
        1,
    );
    let xml = roxmltree::Document::parse_with_options(
        &text,
        roxmltree::ParsingOptions {
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let element = |path: &str| {
        let mut node = xml.root_element();
        if !node.has_tag_name("metadata") {
            return None;
        }
        for name in path.split('/') {
            let mut matches = node.children().filter(|n| n.has_tag_name(name));
            node = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
        }
        Some(node)
    };
    check_heights(element("spref")?)?;
    let field = |path: &str| plain_text(element(path)?);
    let description = field("idinfo/descript/abstract")?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let acquired_from = date(field("idinfo/timeperd/timeinfo/rngdates/begdate")?)?;
    let acquired_through = date(field("idinfo/timeperd/timeinfo/rngdates/enddate")?)?;
    let published = date(field("idinfo/citation/citeinfo/pubdate")?)?;
    if acquired_from > acquired_through
        || acquired_through > published
        || Some(&published) != c.publication_date.as_ref()
        || field("idinfo/citation/citeinfo/title")? != tile.title()
        || field("spref/horizsys/planar/gridsys/gridsysn")?
            != format!("NAD83 / UTM zone {}N", tile.utm_zone)
        || field("spref/horizsys/planar/gridsys/utm/utmzone")?
            .parse::<u8>()
            .ok()?
            != tile.utm_zone
        || !standard_heights(&description)
        || field("idinfo/timeperd/current")? != "publication date"
    {
        return None;
    }
    Some(SurveyTile {
        footprint: tile,
        acquired_from,
        acquired_through,
        time_basis:
            "USGS tile FGDC time period (currency: publication date). Exact capture day unknown."
                .into(),
        metadata_location: location,
        metadata_sha256: sha256_hex(bytes),
        vertical_reference: "NAVD88".into(),
        vertical_unit: "metres".into(),
        object_bytes: c.size_bytes?,
    })
}

/// Resolve at most sixteen 128 KiB records. An unverified or unavailable
/// record cannot make a neighbouring tile eligible to cover its footprint.
pub(super) fn choices(
    p: &super::PreparedElevationQuery,
    candidates: &mut [ElevationCandidate],
    fetch: &mut Fetch<'_>,
) -> Result<Vec<SurveyChoice>, SessionError> {
    if candidates.len() > USGS_MAX_TILES as usize {
        return Err(invalid(
            "/area",
            "range",
            "More than 16 project tiles. Choose a smaller area or usgs.3dep-13as",
        ));
    }
    // A candidate is joined to its survey by TNM source ID, including in
    // the native review. Ambiguous joins must fail before any sidecar read.
    let mut seen = BTreeSet::new();
    if candidates.iter().any(|c| !seen.insert(&c.source_id)) {
        return Err(invalid(
            "/source_id",
            "conflict",
            "The National Map repeated a project source ID. Inspect the area again.",
        ));
    }
    let mut groups = BTreeMap::<(String, u8), Vec<usize>>::new();
    for (i, candidate) in candidates.iter_mut().enumerate() {
        let Some(tile) = candidate
            .download_url
            .strip_prefix(&p.prefix)
            .and_then(ProjectFootprint::parse)
        else {
            continue;
        };
        groups
            .entry((tile.project_id.clone(), tile.utm_zone))
            .or_default()
            .push(i);
        if candidate.title != tile.title()
            || !super::in_conus(&candidate.bounds)
            || candidate.size_bytes.is_none_or(|n| n == 0)
            || candidate.format != "GeoTIFF"
        {
            continue;
        }
        let location = format!("{}{}", p.prefix, tile.xml_path());
        let response = fetch(&location, 128 * 1024)?;
        if response.status == 200 {
            candidate.survey = parse_record(candidate, tile, location, &response.bytes);
        }
    }
    let mut choices = Vec::new();
    for ((project_id, utm_zone), indices) in groups {
        let horizontal_crs = format!("EPSG:269{utm_zone:02}");
        let mut cells = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut dates = Vec::new();
        let mut blocker = None;
        for i in indices {
            let c = &candidates[i];
            ids.insert(c.source_id.clone());
            let Some(tile) = c.survey.as_ref() else {
                blocker = Some("Unverified tile metadata. A matching survey, vintage and NAVD88 elevations in metres are required.".to_string());
                continue;
            };
            if !cells.insert((tile.footprint.x, tile.footprint.y)) {
                blocker = Some("Duplicate survey footprint. Choose another project.".into());
            }
            dates.push(tile);
        }
        let mut uncovered = Vec::new();
        match Window::for_area(&p.area.bounds, &horizontal_crs) {
            Ok(w) => {
                uncovered = w.gaps(&cells);
                if !uncovered.is_empty() {
                    blocker.get_or_insert_with(|| {
                        format!(
                            "Uncovered tiles {}. Reduce the area or choose another project.",
                            uncovered.join(", ")
                        )
                    });
                }
            }
            Err(reason) => {
                blocker.get_or_insert_with(|| reason.to_string());
            }
        }
        let verified = !dates.is_empty() && dates.len() == ids.len();
        choices.push(SurveyChoice {
            project_id,
            utm_zone,
            horizontal_crs,
            vertical_reference: if verified { "NAVD88" } else { "unverified" }.into(),
            vertical_unit: if verified { "metres" } else { "unverified" }.into(),
            acquired_from: dates
                .iter()
                .map(|tile| &tile.acquired_from)
                .min()
                .cloned()
                .unwrap_or_default(),
            acquired_through: dates
                .iter()
                .map(|tile| &tile.acquired_through)
                .max()
                .cloned()
                .unwrap_or_default(),
            source_ids: ids.into_iter().collect(),
            overlap_priority: PROJECT_PRIORITY.into(),
            uncovered,
            blocker,
        });
    }
    Ok(choices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_testkit::catalog::usgs_project as fx;

    fn accepts(y: u16, project: &str, declaration: &str) -> bool {
        let xml = fx::metadata(y, project).replace("</spref>", &format!("{declaration}</spref>"));
        accepts_xml(y, project, &xml)
    }

    fn accepts_xml(y: u16, project: &str, xml: &str) -> bool {
        let tile = ProjectFootprint {
            project_id: project.into(),
            utm_zone: 13,
            x: 47,
            y,
        };
        let candidate: ElevationCandidate = serde_json::from_value(serde_json::json!({
            "source_id": "fixture", "title": tile.title(),
            "publication_date": if project == fx::OTHER { "2022-02-10" } else { "2026-03-20" },
            "download_url": fx::route(y, project, false), "size_bytes": 1024,
            "bounds": {"west": -105.35, "south": 39.92, "east": -105.23, "north": 40.12},
            "format": "GeoTIFF", "horizontal_crs": tile.crs(),
            "native_resolution": "1 m", "selected": false
        }))
        .unwrap();
        parse_record(
            &candidate,
            tile,
            fx::route(y, project, true),
            xml.as_bytes(),
        )
        .is_some()
    }

    const ALT: &str = "<altsys><altdatum>NAVD88</altdatum><altunits>meters</altunits></altsys>";

    #[test]
    fn boulder_height_evidence_must_be_a_complete_unambiguous_sentence() {
        let xml = fx::metadata(443, fx::PROJECT);
        let accepts = |text: &str| accepts_xml(443, fx::PROJECT, text);
        let wrapped = xml
            .replace(
                "All bare earth",
                "UTM in units of meters (NAD83).  All bare\nearth",
            )
            .replace(
                "(NAVD88).",
                "(NAVD88). Each tile is distributed in the UTM Zone in which it lies.",
            );
        assert!(accepts(&wrapped));
        for ambiguous in [
            xml.replace("All bare", "Not all bare"),
            xml.replace("All bare", "It is false that All bare"),
            xml.replace("(NAVD88).", "(NAVD88) or NGVD29."),
            xml.replace("(NAVD88).", "(NAVD88), except on the western edge."),
            xml.replace("(NAVD88).", "(NAVD88). Some tiles use NGVD29."),
            xml.replace("(NAVD88).", "(NAVD88). Heights are in feet."),
        ] {
            assert!(!accepts(&ambiguous));
        }
    }

    #[test]
    fn boulder_fgdc_with_and_without_structured_heights() {
        for (y, project) in [(443, fx::PROJECT), (444, fx::PROJECT), (443, fx::OTHER)] {
            assert!(accepts(y, project, ""));
        }
        for system in [
            ALT,
            "<altsys><altdatum>North American Vertical Datum of 1988</altdatum>
                <altres>0.01</altres><altunits>Metres</altunits><altenc>Attribute values</altenc></altsys>",
        ] {
            assert!(accepts(444, fx::PROJECT, &format!("<vertdef>{system}</vertdef>")));
        }
    }

    #[test]
    fn boulder_fgdc_vertical_conflicts_override_the_standard_abstract() {
        let valid = format!("<vertdef>{ALT}</vertdef>");
        for declaration in [
            valid.replace("NAVD88", "NGVD29"),
            valid.replace("meters", "feet"),
            valid.replace("NAVD88", "NAVD88 or NGVD29"),
            valid.replace("meters", "meters or feet"),
            valid.replace("NAVD88", "NAVD88<note>NGVD29</note>"),
            valid.replace("meters", "meters<!-- or -->feet"),
            valid.replace("<altdatum>NAVD88</altdatum>", ""),
            valid.replace("<altunits>meters</altunits>", ""),
            valid.replace("</altsys>", "<altunits>meters</altunits></altsys>"),
            valid.replace("</altsys>", "<altdatum>NGVD29</altdatum></altsys>"),
            format!("<vertdef>{ALT}{ALT}</vertdef>"),
            format!("<vertdef>{ALT}<depthsys/></vertdef>"),
            format!("<vertdef>ambiguous{ALT}</vertdef>"),
            "<vertdef><depthsys/></vertdef>".into(),
            "<vertdef/>".into(),
            valid.repeat(2),
        ] {
            assert!(!accepts(444, fx::PROJECT, &declaration), "{declaration}");
        }
    }
}
