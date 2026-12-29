//! USDA NAIP analytic tiles. The inspected subset is deliberately bounded.
//! No discovered URL, alternate delivery host or partner collection can enter Add.
use crate::GeographicBounds;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

pub const HOST: &str = "naip-analytic.s3.us-west-2.amazonaws.com";
pub const PROFILE: &str = "naip-aws";
pub const SIGNED_HOST: &str = "naipeuwest.blob.core.windows.net";
pub const IDS: [&str; 2] = ["naip.co-2023-30cm", "naip.co-2021-60cm"];
pub const COST: &str =
    "AWS Requester Pays. Approve the selected payer for each Add. No signed mirror fallback.";
pub const TERMS: &str = "USDA NAIP, Public Domain with Attribution per AWS Open Data Registry. Retain USDA, year and Esri processing credit. No NAIP Plus.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NaipTile {
    pub earth_id: String,
    pub computer_id: String,
    pub date: String,
    pub bbox: [f64; 4],
    pub epsg: u32,
    /// Source rows, columns.
    pub shape: [usize; 2],
    /// Upper left outer corner, NAD83 UTM metres represented in centimetres.
    pub origin_cm: [i64; 2],
    pub gsd_cm: i64,
    pub key: String,
    pub computer_path: String,
}

impl NaipTile {
    pub fn bounds(&self) -> GeographicBounds {
        let [west, south, east, north] = self.bbox;
        GeographicBounds {
            west,
            south,
            east,
            north,
        }
    }
    pub fn url(&self) -> String {
        format!("https://{HOST}/{}", self.key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NaipProduct {
    Analytic,
    RenderedRgb,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NaipSurvey {
    pub dataset_id: String,
    pub year: u16,
    pub product: NaipProduct,
    pub bands: Vec<String>,
    pub priority: Vec<NaipTile>,
    pub delivery_host: String,
    pub alternate_host: String,
    pub alternate_access: String,
    pub cost: String,
    pub terms: String,
    pub policy: String,
}

pub fn review(
    id: &str,
    product: NaipProduct,
    require_nir: bool,
) -> Result<NaipSurvey, &'static str> {
    let (year, step) = match id {
        "naip.co-2023-30cm" => (2023, 30),
        "naip.co-2021-60cm" => (2021, 60),
        _ => {
            return Err(
                "Choose a reviewed USDA NAIP survey. NAIP Plus and partner items are excluded.",
            );
        }
    };
    if product == NaipProduct::RenderedRgb && require_nir {
        return Err(
            "A rendered RGB preview has no near infrared band. Choose an analytic RGBIR tile.",
        );
    }
    static ITEMS: OnceLock<Vec<NaipTile>> = OnceLock::new();
    let items = ITEMS.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/naip-colorado.json"))
            .expect("checked NAIP inventory")
    });
    let mut priority: Vec<_> = items
        .iter()
        .filter(|i| i.gsd_cm == step && i.date.starts_with(&format!("{year}-")))
        .cloned()
        .collect();
    priority.sort_by_key(|i| std::cmp::Reverse(i.origin_cm[1]));
    if priority.len() != 2
        || priority.iter().any(|i| {
            i.epsg != 26913
                || !i.bounds().is_valid()
                || !i.key.starts_with(&format!("co/{year}/{step}cm/rgbir_cog/"))
                || !i.key.ends_with(".tif")
                || i.key.contains("..")
                || i.key.rsplit('/').next() != i.computer_path.rsplit('/').next()
                || !i
                    .key
                    .bytes()
                    .chain(i.computer_path.bytes())
                    .all(|b| b.is_ascii_alphanumeric() || b"_/.".contains(&b))
        })
    {
        return Err("The reviewed NAIP pair is incomplete. No mirror was substituted.");
    }
    let analytic = product == NaipProduct::Analytic;
    let mut bands = vec!["red".to_owned(), "green".to_owned(), "blue".to_owned()];
    if analytic {
        bands.push("nir".to_owned())
    }
    Ok(NaipSurvey {
        dataset_id:id.into(), year, product, bands, priority,
        delivery_host: if analytic { HOST } else { "planetarycomputer.microsoft.com" }.into(),
        alternate_host: SIGNED_HOST.into(),
        alternate_access:"Planetary Computer requires a temporary signature. Metadata comparison only. Check its terms separately.".into(),
        cost: if analytic { COST } else { "Display preview only. No analytic data." }.into(),
        terms: if analytic { TERMS } else { "Not approved for storage or export." }.into(),
        policy: if analytic {
            "Northern tile first. Retain all four channels from one source per cell. No cross-year gap fill."
        } else {
            "Display RGB only. No near infrared band. Analytic mosaic rules do not apply."
        }.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn naip_retains_distinct_ids_dates_native_size_and_nir() {
        for (id, step, date) in [(IDS[0], 30, "2023-09-25"), (IDS[1], 60, "2021-07-26")] {
            let s = review(id, NaipProduct::Analytic, true).unwrap();
            assert_eq!(s.bands, ["red", "green", "blue", "nir"]);
            assert!(s.policy.contains("four channels"));
            let [a, b] = &s.priority[..] else {
                panic!("two tiles")
            };
            assert_eq!(a.date, date);
            assert!(a.origin_cm[1] > b.origin_cm[1]);
            assert!(a.bounds().intersects(&b.bounds()));
            assert_eq!(a.gsd_cm, step);
            assert_eq!(a.gsd_cm, b.gsd_cm);
            assert!(
                a.url()
                    .starts_with("https://naip-analytic.s3.us-west-2.amazonaws.com/co/")
            );
            assert!(!serde_json::to_string(&s).unwrap().contains('?'));
        }
        assert!(review(IDS[0], NaipProduct::RenderedRgb, true).is_err());
        let display = review(IDS[0], NaipProduct::RenderedRgb, false).unwrap();
        assert_eq!(display.bands, ["red", "green", "blue"]);
        assert!(display.policy.contains("RGB only"));
        assert!(!display.policy.contains("four channels"));
        let e = review("naip-plus?sig=secret", NaipProduct::Analytic, false).unwrap_err();
        assert!(!e.contains("secret"));
    }
}
