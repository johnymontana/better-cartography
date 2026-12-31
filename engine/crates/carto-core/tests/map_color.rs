//! Check the actual class colors returned by the three Assistant preview
//! recipes. App CI separately exercises imports, SQL and tool delivery.
use carto_core::thematic::{Method, Observation, Summary, ThematicClass, ThematicSpec, estimate};
use carto_core::{Color, library};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

fn preview(input: &str, field: &str) -> (Vec<ThematicClass>, Summary) {
    let mock: Value = serde_json::from_str(input).unwrap();
    let step = mock["script"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step[0]["tool"] == "style_thematic_preview")
        .unwrap();
    let spec: ThematicSpec = serde_json::from_value(step[0]["arguments"]["spec"].clone()).unwrap();
    let palette = spec.palette.as_ref().unwrap();
    assert_eq!(Some(palette), library::ramp(&palette.name));
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../evals/skills/data/districts.geojson"
    ))
    .unwrap();
    let rows: Vec<_> = fixture["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|feature| match feature["properties"][field].as_str() {
            None => Observation::Null,
            Some(value) if spec.method == Method::Categorical => {
                Observation::Category(value.into())
            }
            Some(value) => value
                .parse()
                .map_or(Observation::Invalid, Observation::Number),
        })
        .collect();
    let (key, summary) = estimate(&spec, &rows, &AtomicBool::new(false)).unwrap();
    assert_ne!(spec.null_color, spec.invalid_color);
    assert!(
        key.iter()
            .all(|row| row.color != spec.null_color && row.color != spec.invalid_color)
    );
    (key, summary)
}

// Relative Y and CIE L* have the same order at a fixed white point.
fn luminance(class: &ThematicClass) -> f64 {
    let linear = |channel: u8| {
        let v = f64::from(channel) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let Color { r, g, b, .. } = class.color;
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

#[test]
fn qualitative_hues_have_distinct_identities_without_a_lightness_ranking() {
    let (key, summary) = preview(
        include_str!("../../../../evals/skills/mocks/sk10-land-cover.mock.json"),
        "land_cover",
    );
    assert_eq!(summary.counts, [2, 2, 2]);
    assert_eq!(
        key.iter()
            .map(|c| c.category.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["Lake", "Meadow", "Woodland"]
    );
    assert!(
        key.iter()
            .enumerate()
            .all(|(i, row)| key[..i].iter().all(|other| row.color != other.color))
    );
    assert!(luminance(&key[0]) < luminance(&key[1]) && luminance(&key[1]) > luminance(&key[2]));
}

#[test]
fn comparable_rates_keep_colors_and_empty_classes_despite_an_outlier() {
    let script = include_str!("../../../../evals/skills/mocks/sk11-fixed-rates.mock.json");
    let (first, original) = preview(script, "vacancy_pct");
    let (second, current) = preview(script, "next_pct");
    assert_eq!(first, second);
    assert_eq!(original.counts, [1, 1, 1, 1, 1]);
    assert_eq!(current.counts, [3, 0, 0, 0, 2]);
    assert_eq!(
        (current.maximum, current.nulls, current.invalid),
        (Some(100.), 1, 1)
    );
    assert!(
        second
            .windows(2)
            .all(|pair| luminance(&pair[0]) > luminance(&pair[1]))
    );
}

#[test]
fn signed_whole_points_have_distinct_ordered_arms_around_zero() {
    let (key, summary) = preview(
        include_str!("../../../../evals/skills/mocks/sk12-change.mock.json"),
        "change_pp",
    );
    assert_eq!(summary.counts, [1, 1, 1, 1, 1]);
    assert_eq!(
        (key[2].lower_inclusive, key[2].upper_exclusive),
        (Some(-0.5), Some(0.5))
    );
    assert!(
        key[..=2]
            .windows(2)
            .all(|pair| luminance(&pair[0]) < luminance(&pair[1]))
    );
    assert!(
        key[2..]
            .windows(2)
            .all(|pair| luminance(&pair[0]) > luminance(&pair[1]))
    );
    assert!(key[0].color.b > key[0].color.r && key[4].color.r > key[4].color.b);
}
