//! One offline read for native, CLI, capability and local proposals.
//! A text goal never changes the frozen acquisition area or initiates Add.
use crate::catalog::invalid;
use crate::{NaturalEarthComparison, NaturalEarthRequest, Session, SessionError};
use carto_catalog::natural_earth::{BoundaryPolicy, NaturalEarthTheme as Theme};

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
        let scales = [(110, "110m"), (50, "50m"), (10, "10m")]
            .into_iter()
            .filter_map(|(scale, name)| {
                let million = words
                    .windows(2)
                    .any(|pair| pair[1] == "million" && pair[0].parse::<u16>().ok() == Some(scale));
                (has(&[name]) || million).then_some(scale)
            })
            .collect::<Vec<_>>();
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
            (Theme::Places, &["places", "cities", "towns"]),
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
        if scales.len() > 1 {
            return Err(invalid(
                "/text",
                "conflict",
                "Select one Natural Earth scale in Compare scales.",
            ));
        }
        let mut views = Vec::new();
        if has(&["uk", "gbr", "british"]) || text.contains("united kingdom") {
            views.push(BoundaryPolicy::UnitedKingdom)
        }
        if has(&["iso"]) {
            views.push(BoundaryPolicy::Iso)
        }
        if text.contains("de facto") || text.contains("de-facto") {
            views.push(BoundaryPolicy::DeFacto)
        }
        if views.len() > 1 {
            return Err(invalid(
                "/text",
                "conflict",
                "Choose one boundary policy in Compare scales.",
            ));
        }
        let mut comparison = self.catalog_natural_earth_compare(NaturalEarthRequest {
            theme: *theme,
            ground_width_km: if world { 40_075. } else { 1500. },
            print_width_mm: if world { 350. } else { 150. },
            scale_millions: scales.first().copied(),
            boundary: views.first().copied(),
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
        assert!(s.job_list().is_empty());
    }
}
