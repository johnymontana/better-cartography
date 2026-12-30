//! `carto catalog propose <PACKAGE> "<request>"` (#362, CAT-07): the
//! catalog plan proposal the assistant offers for the same request, for the
//! package's map extent (or a view snapshot, a typed place, or #778's typed
//! bounds, route corridor or selected polygon), offline. Prints `words …`,
//! `unmatched …`, `uncovered …` (matched words no candidate covers),
//! `not searched …` (words past the eight-word cap), one `candidate <dataset_id>  <title>  matched <field:term,…>
//! plan <plan_id>  acquirable|blocked: <reasons>` line per dataset, then
//! `area <w,s,e,n> EPSG:4326 lon_lat, frozen at revision <n>`, `proposal
//! <id>` and `nothing was sent; add from the catalog or with carto catalog
//! add`. Saves nothing. `--json` prints the engine's `CatalogProposal`
//! exactly, as `Engine.catalog_propose` and `catalog.proposal.get` return
//! it; each candidate's `plan_request` is what `carto catalog plan` takes.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use carto_session::{Bbox, CatalogProposal, ProposalRequest, Session};

use crate::catalog::{AreaChoiceArgs, PlanArea, load_credentials, plan_choice_area};

/// The arguments of `carto catalog propose`.
#[derive(clap::Args, Debug, Clone)]
pub(crate) struct ProposeArgs {
    package: PathBuf,
    /// The request in words, as the user wrote it ("Get trails and huts
    /// for this valley").
    text: String,
    /// Plan these datasets (up to three) instead of the ones the words
    /// match.
    #[arg(long = "dataset")]
    dataset_ids: Vec<String>,
    /// Same SearchFilters JSON object accepted by catalog search.
    #[arg(long, value_parser = crate::catalog::parse_search_filters)]
    filters: Option<Box<carto_session::SearchFilters>>,
    #[arg(long, value_enum, default_value_t = PlanArea::MapExtent)]
    area: PlanArea,
    /// The current view's extent in map CRS units, for --area current-view.
    #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
    view_extent: Option<Bbox>,
    /// The place's name, for --area place (the CLI never looks it up).
    #[arg(long)]
    place_name: Option<String>,
    /// The place's bounds in lon/lat degrees (EPSG:4326),
    /// west,south,east,north, for --area place.
    #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
    place_bounds: Option<Bbox>,
    /// --bounds, --line, --feature and --distance (#778). Every dataset
    /// keeps intersecting features whole: --area-rule clip is refused.
    #[command(flatten)]
    choice: Box<AreaChoiceArgs>,
    #[arg(long)]
    json: bool,
}

pub(crate) fn lines(
    args: ProposeArgs,
    open: impl Fn(&Path) -> Result<Session>,
) -> Result<Vec<String>> {
    if args.choice.rule() != carto_session::AreaRule::Intersect {
        bail!(
            "catalog propose keeps intersecting features whole; plan one dataset with \
             --area-rule clip"
        );
    }
    let area = plan_choice_area(
        args.area,
        args.view_extent,
        (args.place_name, args.place_bounds),
        &args.choice,
    )?;
    let mut session = open(&args.package)?;
    // As `catalog plan`: a plan names the connected profile, never a key.
    load_credentials(&mut session)?;
    let proposal = session
        .catalog_propose(ProposalRequest {
            filters: *args.filters.unwrap_or_default(),
            text: args.text,
            area,
            dataset_ids: args.dataset_ids,
        })
        .context("proposing catalog plans")?;
    if args.json {
        return Ok(vec![serde_json::to_string(&proposal)?]);
    }
    Ok(proposal_lines(&proposal))
}

fn list(words: &[String]) -> String {
    if words.is_empty() {
        "none".into()
    } else {
        words.join(" ")
    }
}

/// The lines of a proposal, in the order the module doc names.
pub(crate) fn proposal_lines(p: &CatalogProposal) -> Vec<String> {
    let mut out = vec![
        format!("words {}", list(&p.words)),
        format!("unmatched {}", list(&p.unmatched)),
        format!("uncovered {}", list(&p.uncovered)),
        format!("not searched {}", list(&p.not_searched)),
    ];
    if let Some(comparison) = &p.natural_earth {
        out.push(comparison.explanation());
    }
    if p.candidates.is_empty() {
        out.push("candidates none: no bundled dataset matches the words".into());
    }
    for c in &p.candidates {
        if let Some(b) = &c.boundary {
            out.push(format!(
                "{}  {}  credit {}",
                b.source,
                b.detail(),
                b.credit.as_deref().unwrap_or("unverified")
            ));
        }
        let matched: Vec<String> = c
            .matched
            .iter()
            .map(|m| format!("{}:{}", m.field, m.term))
            .collect();
        let verdict = if c.acquirable {
            "acquirable".to_string()
        } else {
            let reasons: Vec<String> = c.blockers.iter().map(|b| b.reason()).collect();
            format!("blocked: {}", reasons.join("; "))
        };
        out.push(format!(
            "candidate {}  {}  matched {}  plan {}  {verdict}",
            c.dataset_id,
            c.title,
            if matched.is_empty() {
                "none".into()
            } else {
                matched.join(",")
            },
            c.plan_id
        ));
        if let Some(usage) = &c.service_use {
            out.push(format!("use  {usage}"));
        }
        if c.dataset_id.starts_with("hydrosheds.") {
            out.push(c.summary.clone());
            if let Some(credit) = &c.attribution {
                out.push(credit.clone());
            }
        }
        if let Some(text) = c.review_text() {
            out.push(format!("review  {text}"));
        }
        if let Some(review) = &c.release_review {
            out.push(format!("edition review  {}", review.message));
        }
    }
    let b = &p.area.bounds;
    out.push(format!(
        "area {:.6},{:.6},{:.6},{:.6} {} {}, frozen at revision {}",
        b.west, b.south, b.east, b.north, p.area.crs, p.area.axis_order, p.area.frozen_at_revision
    ));
    out.push(format!("proposal {}", p.proposal_id));
    out.push("nothing was sent; add from the catalog or with carto catalog add".into());
    out
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use crate::{Cli, Command};

    fn run(command: &[&str]) -> anyhow::Result<Vec<String>> {
        let mut full = vec!["carto", "catalog"];
        full.extend_from_slice(command);
        let action = match Cli::try_parse_from(full)?.command {
            Command::Catalog { action } => action,
            _ => panic!("expected carto catalog"),
        };
        crate::catalog::lines(action, |p| crate::open_cli_session_in(p, None))
    }

    #[test]
    fn gbopen_cli_proposal_keeps_the_restricted_choice_and_credits_the_alternative() {
        use carto_catalog::boundary::{GADM, SIMPLIFIED};

        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("boundaries.bcarto");
        carto_session::Session::new("Boundaries")
            .save_package(&package)
            .unwrap();
        let path = package.to_str().unwrap();
        let goal = "Download and package GADM";
        let lines = run(&["propose", path, goal]).unwrap();
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with(&format!("candidate {GADM} "))
                    && line.contains("blocked:")
                    && line.contains("permission"))
        );
        assert!(lines.iter().any(|line| line.contains("USA ADM1")
            && line.contains("2018")
            && line.contains("simplified")
            && line.contains("www.geoboundaries.org")));
        let raw = run(&["propose", path, goal, "--json"]).unwrap();
        let proposal: carto_session::CatalogProposal = serde_json::from_str(&raw[0]).unwrap();
        assert_eq!(proposal.candidates.len(), 2);
        assert_eq!(proposal.candidates[0].dataset_id, GADM);
        assert!(!proposal.candidates[0].acquirable);
        assert_eq!(proposal.candidates[1].dataset_id, SIMPLIFIED);
        assert!(proposal.candidates[1].acquirable);
        assert!(run(&["propose", path, goal, "--dataset", SIMPLIFIED]).is_err());
    }

    #[test]
    fn water_cli_proposal_reports_discharge_once_without_assuming_observations() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("water.bcarto");
        let mut session = carto_session::Session::new("Watershed");
        session.set_crs("EPSG:4326").unwrap();
        session
            .set_view_extent(carto_session::Bbox::new(-105.18, 40.05, -105.17, 40.06))
            .unwrap();
        session.save_package(&package).unwrap();
        let output = run(&[
            "propose",
            package.to_str().unwrap(),
            "Show streamflow in this watershed last month",
        ])
        .unwrap();
        let notes: Vec<_> = output
            .iter()
            .filter(|line| line.contains("Discharge 00060"))
            .collect();
        assert_eq!(notes.len(), 1, "{output:?}");
        for part in [
            "UTC",
            "ft³/s",
            "m³/s",
            "unknown until Add",
            "do not mean zero",
        ] {
            assert!(notes[0].contains(part), "{output:?}");
        }
        assert!(
            output
                .iter()
                .any(|line| line.starts_with("candidate usgs-water.continuous ")
                    && line.contains("blocked:"))
        );
    }

    #[test]
    fn hydrosheds_cli_proposal_preserves_credit_and_regional_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("water.bcarto");
        let mut s = carto_session::Session::new("Water");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(carto_session::Bbox::new(-110.85, 43.65, -110.70, 43.8))
            .unwrap();
        s.save_package(&package).unwrap();
        let name = package.to_str().unwrap();
        let text = "rivers and lakes in this watershed";
        let result = run(&["propose", name, text, "--json"]).unwrap();
        let p: carto_session::CatalogProposal = serde_json::from_str(&result[0]).unwrap();
        assert_eq!(p.candidates.len(), 2);
        assert_eq!(p.candidates[0].dataset_id, "hydrosheds.rivers-na");
        assert_eq!(p.candidates[1].dataset_id, "hydrosheds.lakes");
        let summary = run(&["propose", name, text]).unwrap().join(" ");
        for phrase in [
            "0.1 m³/s",
            "10 ha",
            "unknown",
            "10.1002/hyp.9740",
            "10.1038/ncomms13603",
        ] {
            assert!(summary.contains(phrase));
        }
        let refused = run(&["plan", name, "hydrosheds.rivers-gr", "--json"]).unwrap();
        let plan: serde_json::Value = serde_json::from_str(&refused[0]).unwrap();
        assert_eq!(plan["acquirable"], false);
    }

    /// CAT-07: `carto catalog propose --json` prints what the session
    /// proposes, and each candidate's plan request, given to `carto catalog
    /// plan --json` with the same area, gives the same plan id. Saves
    /// nothing.
    #[test]
    fn catalog_cli_propose_equals_the_session_and_its_plans() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut session = carto_session::Session::new("Propose");
        session.set_crs("EPSG:4326").unwrap();
        session
            .set_view_extent(carto_session::Bbox::new(-110.85, 43.65, -110.70, 43.80))
            .unwrap();
        session.save_package(&package).unwrap();
        let before = std::fs::read(package.join("project.json")).unwrap();
        let p = package.to_str().unwrap();
        let old = "Get buildings from 2026-09-23.1 here";
        let review = run(&["propose", p, old]).unwrap();
        assert!(
            review
                .iter()
                .any(|line| line.starts_with("edition review") && line.contains("Preview Refresh"))
        );
        let old_json = run(&["propose", p, old, "--json"]).unwrap();
        let proposal: carto_session::CatalogProposal = serde_json::from_str(&old_json[0]).unwrap();
        let candidate = &proposal.candidates[0];
        let mut example = proposal.clone();
        let row = &mut example.candidates[0];
        row.dataset_id = "census.county-2024-20m".into();
        row.summary = "Check the GEOID".into();
        assert!(
            super::proposal_lines(&example)
                .iter()
                .any(|s| s == "review  Check the GEOID")
        );
        let row = &mut example.candidates[0];
        row.dataset_id = "wfs.untrusted".into();
        assert_eq!(row.review_text(), None);
        row.dataset_id = "opentopography.usgs-1m".into();
        row.summary = "\x1b[0m".into();
        assert_eq!(row.review_text(), None);
        row.summary = "a".repeat(2049);
        assert_eq!(row.review_text(), None);
        assert_eq!(
            candidate.release_review.as_ref().unwrap().replacement,
            candidate.release_id
        );
        let text = "Get trails and huts for this valley";
        let json = run(&["propose", p, text, "--json"]).unwrap();
        assert_eq!(json.len(), 1);
        let direct = crate::open_cli_session_in(&package, None)
            .unwrap()
            .catalog_propose(carto_session::ProposalRequest {
                filters: Default::default(),
                text: text.into(),
                area: carto_session::AreaKind::MapExtent,
                dataset_ids: vec![],
            })
            .unwrap();
        assert_eq!(json[0], serde_json::to_string(&direct).unwrap());
        for c in &direct.candidates {
            let plan = run(&["plan", p, &c.dataset_id, "--json"]).unwrap();
            let plan: serde_json::Value = serde_json::from_str(&plan[0]).unwrap();
            assert_eq!(plan["plan_id"], c.plan_id.as_str(), "{}", c.dataset_id);
        }
        let out = run(&["propose", p, text]).unwrap();
        assert_eq!(out[0], "words trails huts valley");
        assert_eq!(out[1], "unmatched valley");
        assert_eq!(out[2], "uncovered none");
        assert_eq!(out[3], "not searched none");
        assert!(
            out[4].starts_with("candidate overture.places  Places  matched "),
            "{out:?}"
        );
        assert!(out[4].ends_with("acquirable"), "{}", out[4]);
        assert!(
            out[5].starts_with("candidate overture.transportation  "),
            "{out:?}"
        );
        assert!(out[6].starts_with("area -110.850000,43.650000,-110.700000,43.800000 EPSG:4326 lon_lat, frozen at revision "), "{}", out[6]);
        assert_eq!(out[7], format!("proposal {}", direct.proposal_id));
        assert!(out[8].starts_with("nothing was sent"));
        let editable = run(&["propose", p, "Get editable trails"]).unwrap();
        assert!(
            editable
                .iter()
                .any(|line| line.contains("Editable features · completeness unknown until Add"))
        );
        // Named datasets, a blocked one, and a request no dataset matches.
        let out = run(&["propose", p, "land", "--dataset", "overture.land_cover"]).unwrap();
        assert!(out[4].contains("blocked: licence to check"), "{out:?}");
        let out = run(&["propose", p, "get the data for this map"]).unwrap();
        assert_eq!(out[0], "words none");
        assert!(out[4].starts_with("candidates none"), "{out:?}");
        // More data than three datasets hold: the rest is named, not lost.
        let out = run(&[
            "propose",
            p,
            "Get roads, buildings, rivers and huts for this valley",
        ])
        .unwrap();
        assert_eq!(out[1], "unmatched valley");
        assert!(out[2] != "uncovered none", "{out:?}");
        assert!(run(&["propose", p, "huts", "--area-rule", "clip"]).is_err());
        assert!(run(&["propose", p, ""]).is_err());
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
    }
}
