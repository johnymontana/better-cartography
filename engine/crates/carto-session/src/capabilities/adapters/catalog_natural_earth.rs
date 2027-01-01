use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, catalog::invalid};
fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    // Never return attacker-supplied field names or enum values.
    let request = serde_json::from_value(a.json("request").unwrap_or_default()).map_err(|_| {
        invalid(
            "/request",
            "range",
            "Use a supported Natural Earth theme, scale, print width and boundary policy.",
        )
    })?;
    let result = s.catalog_natural_earth_compare(request)?;
    Ok(Reply::value(result_json(&result)?, result.explanation()))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[("catalog.natural_earth.get", get)];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{
        Prerequisite,
        conformance::{assert_inspect_matches, assert_reads_every_argument},
        find,
    };
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use serde_json::{Value, json};
    #[test]
    fn catalog_natural_earth_policy_and_shared_fixtures() {
        const GET: &str = "catalog.natural_earth.get";
        let row = find(GET).unwrap();
        assert_eq!(rule_for(row), Rule::Allow);
        assert!(!row.prerequisites.contains(&Prerequisite::Network));
        let mut s = Session::new("Sheet");
        let revision = s.revision();
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../../../testdata/natural-earth-examples/scales.json"
        ))
        .unwrap();
        for case in cases {
            let request = case["request"].clone();
            let args = json!({"request":request});
            let direct = s.catalog_natural_earth_compare(serde_json::from_value(request).unwrap());
            if case["refused"] == true {
                assert!(direct.is_err());
                assert!(matches!(
                    s.invoke(InvokeRequest::new(GET, args)),
                    Outcome::ValidationError { .. }
                ));
                continue;
            }
            let result = direct.unwrap();
            assert_eq!(case["suggested"], result.recommended_millions);
            assert_eq!(case["selected"], result.selected_millions);
            let choice = result.selected();
            if let Some(reason) = case["unavailable"].as_str() {
                assert!(choice.unavailable.as_deref().unwrap().contains(reason));
                assert!(choice.dataset_id.is_none());
            } else {
                assert_eq!(case["dataset_id"].as_str(), choice.dataset_id.as_deref());
                assert_eq!(case["edition"].as_str(), choice.edition.as_deref());
            }
            assert_inspect_matches(&mut s, GET, args.clone(), result_json(&result).unwrap());
            assert_reads_every_argument(&mut s, GET, args);
        }
        let bad = s.invoke(InvokeRequest::new(
            GET,
            json!({"request":{"theme":"secret-example","print_width_mm":350,"ground_width_km":10}}),
        ));
        assert!(!bad.to_json().contains("secret-example"));
        let Outcome::ValidationError { errors } = bad else {
            panic!("invalid theme was accepted")
        };
        assert_eq!(errors[0].path, "/request/theme");
        assert_eq!(errors[0].code, "enum");
        for (id, args) in [
            (
                GET,
                json!({"request":{"theme":"rivers","print_width_mm":350,"ground_width_km":10,"secret-example":"value"}}),
            ),
            (
                GET,
                json!({"request":{"theme":"rivers","print_width_mm":{"token":"secret-example"},"ground_width_km":10}}),
            ),
            (
                "catalog.proposal.get",
                json!({"text":"Get rivers","area":"secret-example"}),
            ),
        ] {
            let outcome = s.invoke(InvokeRequest::new(id, args));
            assert!(matches!(outcome, Outcome::ValidationError { .. }));
            assert!(!outcome.to_json().contains("secret-example"));
        }
        assert_eq!(s.revision(), revision);
        assert!(s.job_list().is_empty());
    }
}
