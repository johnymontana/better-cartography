use anyhow::{Result, anyhow};
use carto_session::{NaturalEarthRequest, Session};
use serde_json::json;

#[derive(clap::Args, Debug, Clone)]
pub(crate) struct Args {
    /// boundaries, places, roads, rail, coastline, rivers, lakes, land,
    /// ocean, physical_labels or shaded_relief
    theme: String,
    #[arg(long)]
    ground_km: f64,
    #[arg(long)]
    width_mm: f64,
    /// Source scale in millions. 10m means 1:10 million.
    #[arg(long)]
    scale: Option<String>,
    /// de_facto, iso or united_kingdom
    #[arg(long)]
    boundary: Option<String>,
    #[arg(long)]
    json: bool,
}

pub(crate) fn lines(args: Args) -> Result<Vec<String>> {
    let scale = args
        .scale
        .map(|s| {
            let s = s.to_lowercase();
            s.strip_suffix('m').unwrap_or(&s).parse::<u16>()
        })
        .transpose()
        .map_err(|_| anyhow!("Choose 110m, 50m or 10m."))?;
    let request:NaturalEarthRequest=serde_json::from_value(json!({"theme":args.theme,"ground_width_km":args.ground_km,"print_width_mm":args.width_mm,"scale_millions":scale,"boundary":args.boundary}))
        .map_err(|_|anyhow!("Use a supported Natural Earth theme, size and boundary policy."))?;
    let comparison = Session::new("Natural Earth").catalog_natural_earth_compare(request)?;
    if args.json {
        return Ok(vec![serde_json::to_string(&comparison)?]);
    }
    let mut lines = vec![comparison.explanation()];
    for choice in comparison.choices {
        let detail = choice.unavailable.unwrap_or_else(|| {
            format!(
                "{} · edition {} · {} bytes",
                choice.dataset_id.unwrap_or_default(),
                choice.edition.unwrap_or_default(),
                choice.bytes.unwrap_or_default()
            )
        });
        lines.push(format!("1:{}M  {detail}", choice.scale_millions));
        if let Some(pack) = choice.pack_id {
            lines.push(format!("  World pack  {pack}"));
        }
    }
    lines.push("Nothing was sent or added.".into());
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    #[test]
    fn catalog_cli_natural_earth_round_trips() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../testdata/catalog-fixtures/natural-earth/scales.json"
        ))
        .unwrap();
        for case in cases {
            let req = &case["request"];
            let result = lines(Args {
                theme: req["theme"].as_str().unwrap().into(),
                ground_km: req["ground_width_km"].as_f64().unwrap(),
                width_mm: req["print_width_mm"].as_f64().unwrap(),
                scale: req["scale_millions"].as_u64().map(|n| format!("{n}m")),
                boundary: req["boundary"].as_str().map(String::from),
                json: true,
            });
            if case["refused"] == true {
                assert!(result.is_err());
                continue;
            }
            let direct = Session::new("CLI")
                .catalog_natural_earth_compare(serde_json::from_value(req.clone()).unwrap())
                .unwrap();
            assert_eq!(result.unwrap(), [serde_json::to_string(&direct).unwrap()]);
        }
    }
}
