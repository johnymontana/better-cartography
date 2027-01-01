//! One offline read for native, CLI, capability and local proposals.
//! A text goal never changes the frozen acquisition area or initiates Add.
use crate::catalog::invalid;
use crate::{NaturalEarthComparison, NaturalEarthRequest, Session, SessionError};
use carto_catalog::natural_earth::{BoundaryPolicy, NaturalEarthTheme as Theme};

// Accept the printed ratio and the commonly abbreviated scale. An
// explicit unsupported denominator must never fall back to a recommendation.
fn requested_scales(text: &str) -> Vec<u64> {
    let text = text.replace(',', "").replace("1 :", "1:");
    let words: Vec<_> = text
        .split(|c: char| !c.is_alphanumeric() && c != ':')
        .filter(|s| !s.is_empty())
        .collect();
    let mut scales = Vec::new();
    let mut ratio = false;
    for (i, token) in words.iter().enumerate() {
        let value = token.strip_prefix("1:");
        if value == Some("") {
            ratio = true;
            continue;
        }
        let number = value.unwrap_or(token);
        let unit = words.get(i + 1).copied();
        let scale = if let Some(m) = number.strip_suffix('m') {
            m.parse::<u64>().ok()
        } else if matches!(unit, Some("million" | "m")) {
            number.parse::<u64>().ok()
        } else if value.is_some() || ratio {
            Some(match number.parse::<u64>() {
                Ok(n) if n % 1_000_000 == 0 => n / 1_000_000,
                _ => 0,
            })
        } else {
            None
        };
        if let Some(scale) = scale
            && !scales.contains(&scale)
        {
            scales.push(scale);
        }
        ratio = false;
    }
    scales
}

fn boundary_policy(words: &[&str]) -> Result<Option<BoundaryPolicy>, SessionError> {
    let conflict = || {
        invalid(
            "/text",
            "conflict",
            "Choose one supported boundary policy in Compare scales. A place name alone does not select a viewpoint.",
        )
    };
    let normalized = words
        .join(" ")
        .replace("united kingdom", "uk")
        .replace("de facto", "defacto");
    let words: Vec<_> = normalized.split_whitespace().collect();
    let mut selected = None;
    let policy = |word| match word {
        "uk" | "gbr" | "british" => Some(BoundaryPolicy::UnitedKingdom),
        "iso" => Some(BoundaryPolicy::Iso),
        "defacto" => Some(BoundaryPolicy::DeFacto),
        _ => None,
    };
    for (i, &word) in words.iter().enumerate() {
        let before = i
            .checked_sub(1)
            .and_then(|j| words.get(j))
            .copied()
            .unwrap_or("");
        let after = words.get(i + 1).copied().unwrap_or("");
        let label = |w| matches!(w, "viewpoint" | "policy" | "perspective" | "pov");
        if label(word) && policy(before).is_none() && policy(after).is_none() {
            return Err(conflict());
        }
        let Some(candidate) = policy(word) else {
            continue;
        };
        if candidate == BoundaryPolicy::UnitedKingdom
            && !(label(before)
                || label(after)
                || matches!(after, "boundaries" | "boundary" | "borders" | "countries"))
        {
            continue;
        }
        if selected.is_some_and(|known| known != candidate) {
            return Err(conflict());
        }
        selected = Some(candidate);
    }
    Ok(selected)
}

impl Session {
    pub fn catalog_natural_earth_compare(
        &self,
        request: NaturalEarthRequest,
    ) -> Result<NaturalEarthComparison, SessionError> {
        let _offline = carto_data::http::NetworkDenied::enter();
        self.catalog()
            .natural_earth_compare(&request)
            .map_err(|e| invalid("/request", "range", e.to_string()))
    }

    /// Only single-theme Natural Earth goals with a named scale or print
    /// context take this path. Keep multi-product searches on normal routing.
    pub(crate) fn natural_earth_intent(
        &self,
        text: &str,
    ) -> Result<Option<NaturalEarthComparison>, SessionError> {
        let text = text.to_lowercase();
        let words: Vec<_> = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect();
        let has = |names: &[&str]| words.iter().any(|w| names.contains(w));
        let world = has(&["world", "global"]);
        let explicit = text.contains("natural earth");
        let scales = requested_scales(&text);
        if !(explicit
            || world
            || !scales.is_empty()
                && has(&["countries", "coastline", "rivers", "boundaries", "lakes"]))
        {
            return Ok(None);
        }
        let mut themes = Vec::new();
        for (theme, names) in [
            (
                Theme::Boundaries,
                &["country", "countries", "boundaries", "borders", "boundary"][..],
            ),
            (Theme::Places, &["places", "city", "cities", "towns"]),
            (Theme::Roads, &["roads"]),
            (Theme::Rail, &["rail", "railroads", "railways"]),
            (Theme::Coastline, &["coastline", "coastlines", "coast"]),
            (Theme::Rivers, &["river", "rivers"]),
            (Theme::Lakes, &["lake", "lakes"]),
            (Theme::Land, &["land"]),
            (Theme::Ocean, &["ocean", "oceans"]),
            (Theme::PhysicalLabels, &["labels"]),
            (Theme::ShadedRelief, &["relief"]),
        ] {
            if has(names) {
                themes.push(theme)
            }
        }
        let [theme] = themes.as_slice() else {
            if themes.contains(&Theme::Boundaries) {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Compare Natural Earth boundaries separately to confirm a viewpoint.",
                ));
            }
            return Ok(None);
        };
        // A global extent can describe a request for numeric terrain.
        // Do not force a land/ocean polygon or a rendered relief instead.
        let terrain = has(&["gebco", "copernicus", "terrarium", "3dep"])
            || has(&["bathymetry", "depth", "depths", "elevation", "elevations"])
            || has(&["dem", "dtm", "dsm"]);
        if !explicit
            && terrain
            && matches!(
                theme,
                Theme::Land | Theme::Ocean | Theme::Coastline | Theme::ShadedRelief
            )
        {
            return Ok(None);
        }
        if scales.len() > 1 {
            return Err(invalid(
                "/text",
                "conflict",
                "Select one Natural Earth scale in Compare scales.",
            ));
        }
        if scales.first().is_some_and(|s| !matches!(s, 10 | 50 | 110)) {
            return Err(invalid(
                "/text",
                "range",
                "Natural Earth supports 1:10M, 1:50M and 1:110M. Choose one available scale explicitly.",
            ));
        }
        let boundary = if *theme == Theme::Boundaries {
            boundary_policy(&words)?
        } else {
            None
        };
        let mut comparison = self.catalog_natural_earth_compare(NaturalEarthRequest {
            theme: *theme,
            ground_width_km: if world { 40_075. } else { 1500. },
            print_width_mm: if world { 350. } else { 150. },
            scale_millions: scales.first().map(|s| *s as u16),
            boundary,
        })?;
        comparison.rationale.insert_str(
            0,
            if world {
                "Assumed world sheet. "
            } else {
                "Assumed regional inset. "
            },
        );
        Ok(Some(comparison))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AreaKind, ProposalRequest};

    #[test]
    fn terrain_requests_do_not_select_natural_earth_from_world_context() {
        let s = Session::new("World");
        let propose = |text: &str, dataset_ids| {
            s.catalog_propose(ProposalRequest {
                text: text.into(),
                area: AreaKind::MapExtent,
                dataset_ids,
                filters: Default::default(),
            })
            .unwrap()
        };
        for (text, id) in [
            (
                "Get global ocean bathymetry from GEBCO",
                "gebco.2026-surface",
            ),
            (
                "Get global land elevation from Copernicus",
                "copernicus.glo-30",
            ),
        ] {
            let found = propose(text, vec![]);
            assert!(found.natural_earth.is_none());
            let (provider, _) = id.split_once('.').unwrap();
            assert!(found.candidates[0].dataset_id.starts_with(provider));
            let named = propose(text, vec![id.into()]);
            assert!(named.natural_earth.is_none());
            assert_eq!(named.candidates.len(), 1);
            assert_eq!(named.candidates[0].dataset_id, id);
        }
        for (text, id) in [
            ("Get Natural Earth ocean here", "natural-earth.ne_10m_ocean"),
            ("Get land for a world map", "natural-earth.ne_110m_land"),
        ] {
            let p = propose(text, vec![]);
            assert!(p.natural_earth.is_some());
            assert_eq!(p.candidates[0].dataset_id, id);
        }
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn natural_earth_proposals_explain_print_scale_and_refuse_an_unavailable_policy() {
        let s = Session::new("World");
        let propose = |text: &str| {
            s.catalog_propose(ProposalRequest {
                text: text.into(),
                area: AreaKind::MapExtent,
                dataset_ids: Vec::new(),
                filters: Default::default(),
            })
        };
        let cities = propose("Get Natural Earth city points for this world map").unwrap();
        assert_eq!(cities.candidates.len(), 1);
        assert_eq!(
            cities.candidates[0].dataset_id,
            "natural-earth.ne_110m_populated_places"
        );
        let p = propose("Get rivers for this world map").unwrap();
        assert_eq!(p.candidates.len(), 1);
        assert_eq!(
            p.candidates[0].dataset_id,
            "natural-earth.ne_110m_rivers_lake_centerlines"
        );
        let comparison = p.natural_earth.unwrap();
        for word in ["generalization", "5.0.0", "350 mm", "1:110M"] {
            assert!(comparison.explanation().contains(word))
        }
        let broad = propose("Get Natural Earth rivers at 1:110 million").unwrap();
        assert!(broad.candidates[0].dataset_id.contains("ne_110m_"));
        let fine = propose("Get Natural Earth 10m rivers for this world map").unwrap();
        assert!(fine.candidates[0].dataset_id.contains("ne_10m_"));
        let err = propose("Get Natural Earth 50m UK boundaries").unwrap_err();
        let SessionError::Validation(errors) = err else {
            panic!("expected a policy conflict")
        };
        assert!(errors[0].message.contains("United Kingdom viewpoint"));
        assert!(propose("Get Natural Earth boundaries").is_err());
        for text in [
            "Get Natural Earth 10m boundaries for the UK from the French viewpoint",
            "Get Natural Earth 10m boundaries for the United Kingdom",
            "Get Natural Earth UK boundaries at 1:50,000,000",
            "Get Natural Earth UK boundaries at 1:50000000",
            "Get Natural Earth UK boundaries at 1:25M",
            "Get Natural Earth rivers at 1:25,000,000",
            "Get Natural Earth 10m UK boundaries from the ISO viewpoint",
        ] {
            assert!(propose(text).is_err(), "{text}");
        }
        let iso =
            propose("Get Natural Earth 1:10,000,000 boundaries for the UK from the ISO viewpoint")
                .unwrap();
        assert_eq!(
            iso.natural_earth.unwrap().boundary,
            Some(BoundaryPolicy::Iso)
        );
        for text in ["1:50,000,000", "1:50000000", "1: 50 million"] {
            let p = propose(&format!("Get Natural Earth rivers at {text}")).unwrap();
            assert!(p.candidates[0].dataset_id.contains("ne_50m_"));
        }
        assert!(s.job_list().is_empty());
    }
}
