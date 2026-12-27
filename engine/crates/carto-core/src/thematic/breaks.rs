use super::*;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

fn check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Classification cancelled.".into());
    }
    Ok(())
}

/// Exact Fisher–Jenks for bounded input. Never sample the tail or split
/// equal observations. Compute weighted SSE with a running variance to avoid
/// subtracting nearly equal prefix sums. Scale by the largest magnitude
/// first so finite outliers cannot overflow the squared distances.
fn natural(sorted: &[f64], k: usize, cancel: &AtomicBool) -> Result<Vec<f64>, String> {
    let mut runs: Vec<(f64, usize)> = Vec::new();
    for &x in sorted {
        if let Some(entry) = runs.last_mut().filter(|entry| entry.0 == x) {
            entry.1 += 1;
        } else {
            if runs.len() == 768 {
                return Err("Natural breaks supports up to 768 distinct values. Choose quantiles or a smaller domain.".into());
            }
            runs.push((x, 1));
        }
    }
    let n = runs.len();
    let k = k.min(n);
    let scale = sorted[0].abs().max(sorted[sorted.len() - 1].abs());
    let mut best = vec![f64::INFINITY; n + 1];
    best[0] = 0.;
    let mut trace = Vec::with_capacity(k);
    for group in 1..=k {
        let mut cost = vec![f64::INFINITY; n + 1];
        let mut prev = vec![0; n + 1];
        for end in group..=n {
            check(cancel)?;
            let (mut count, mut mean, mut sse) = (0., 0., 0.);
            for start in (group - 1..end).rev() {
                let (x, w) = runs[start];
                let w = w as f64;
                let delta = x / scale - mean;
                let combined = count + w;
                sse += delta * delta * (count * w / combined);
                mean += delta * (w / combined);
                count = combined;
                let candidate = best[start] + sse;
                if candidate <= cost[end] {
                    cost[end] = candidate;
                    prev[end] = start;
                }
            }
        }
        best = cost;
        trace.push(prev);
    }
    let mut cuts = Vec::new();
    let mut end = n;
    for step in trace[1..].iter().rev() {
        end = step[end];
        cuts.push(runs[end].0);
    }
    cuts.reverse();
    Ok(cuts)
}

fn numeric(
    spec: &ThematicSpec,
    values: &mut [f64],
    summary: &mut Summary,
    cancel: &AtomicBool,
) -> Result<Vec<f64>, String> {
    values.sort_unstable_by(f64::total_cmp);
    let (&lo, &hi) = (
        values.first().ok_or("No finite values to classify.")?,
        values.last().unwrap(),
    );
    summary.minimum = Some(lo);
    summary.maximum = Some(hi);
    let k = usize::from(spec.classes);
    if lo == hi {
        summary.histogram = vec![values.len()];
    } else {
        let divisor = if (hi - lo).is_finite() { 1. } else { 2. };
        summary.histogram = vec![0; 10];
        for x in values.iter().copied() {
            let t = (x / divisor - lo / divisor) / (hi / divisor - lo / divisor);
            summary.histogram[((t * 10.) as usize).min(9)] += 1;
        }
    }
    if let Some(domain) = &spec.fixed_domain {
        return Ok(domain.cuts.clone());
    }
    if spec.method == Method::Manual {
        return Ok(spec.breaks.clone());
    }
    if lo == hi || k == 1 {
        return Ok(Vec::new());
    }
    if spec.method == Method::NaturalBreaks {
        return natural(values, k, cancel);
    }
    let mut cuts = Vec::with_capacity(k - 1);
    for i in 1..k {
        let cut = if spec.method == Method::Quantile {
            let rank = values[(i * values.len()).div_ceil(k) - 1];
            let Some(&next) = values.get(values.partition_point(|x| *x <= rank)) else {
                break;
            };
            next
        } else {
            let t = i as f64 / k as f64;
            if (hi - lo).is_finite() {
                lo + (hi - lo) * t
            } else {
                (1. - t) * lo + t * hi
            }
        };
        if cut > lo && cut <= hi && cuts.last().is_none_or(|last| cut > *last) {
            cuts.push(cut);
        }
    }
    Ok(cuts)
}

pub fn estimate(
    spec: &ThematicSpec,
    rows: &[Observation],
    cancel: &AtomicBool,
) -> Result<(Vec<ThematicClass>, Summary), String> {
    check(cancel)?;
    spec.validate()?;
    if rows.len() > MAX_ROWS {
        return Err(format!("Classification supports up to {MAX_ROWS} rows."));
    }
    let mut summary = Summary {
        rows: rows.len(),
        ..Summary::default()
    };
    let mut numbers = Vec::new();
    let mut categories: BTreeSet<_> = spec
        .fixed_domain
        .iter()
        .flat_map(|d| d.categories.iter().cloned())
        .collect();
    for row in rows {
        check(cancel)?;
        match row {
            Observation::Number(x) if x.is_finite() && spec.method != Method::Categorical => {
                summary.negative += usize::from(*x < 0.);
                numbers.push(if *x == 0. { 0. } else { *x });
            }
            Observation::Category(value) if spec.method == Method::Categorical => {
                if value.len() > MAX_CATEGORY_BYTES || value.contains('\0') {
                    return Err("A category exceeds 128 bytes or contains NUL.".into());
                }
                if spec.fixed_domain.is_some() && !categories.contains(value) {
                    summary.invalid += 1;
                    continue;
                }
                categories.insert(value.clone());
                if categories.len() > usize::from(spec.classes) {
                    return Err("More distinct values than the selected category limit.".into());
                }
            }
            Observation::Null => summary.nulls += 1,
            Observation::ZeroDenominator => summary.zero_denominators += 1,
            Observation::NonFinite => summary.non_finite += 1,
            Observation::Invalid => summary.invalid += 1,
            _ => return Err("Classification method does not match the source values.".into()),
        }
    }
    summary.excluded =
        summary.nulls + summary.invalid + summary.non_finite + summary.zero_denominators;
    let mut cuts = Vec::new();
    let categories: Vec<_> = categories.into_iter().collect();
    if spec.method == Method::Categorical {
        if categories.is_empty() || summary.rows == summary.excluded {
            return Err("No categories to classify.".into());
        }
        summary.counts = vec![0; categories.len()];
        for row in rows {
            if let Observation::Category(value) = row
                && let Ok(index) = categories.binary_search(value)
            {
                summary.counts[index] += 1;
            }
        }
    } else {
        cuts = numeric(spec, &mut numbers, &mut summary, cancel)?;
        summary.counts = vec![0; cuts.len() + 1];
        for n in numbers {
            summary.counts[cuts.partition_point(|cut| n >= *cut)] += 1;
        }
    }
    check(cancel)?;
    Ok((classes(spec, &categories, &cuts), summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec(method: Method) -> ThematicSpec {
        ThematicSpec {
            value_sql: "people".into(),
            size: None,
            fixed_domain: None,
            palette: None,
            method,
            classes: 3,
            breaks: Vec::new(),
            denominator_sql: None,
            per_square_km: false,
            units: "".into(),
            low: Color::BLACK,
            high: Color::WHITE,
            reverse: false,
            null_color: Color::TRANSPARENT,
            invalid_color: Color::rgb(127, 127, 127),
        }
    }
    #[test]
    fn fixed_palettes_and_domains_preserve_category_identity_and_exact_cuts() {
        use Observation::*;
        let cancel = AtomicBool::default();
        let mut original = spec(Method::Categorical);
        let palette = crate::library::ramp("Trail Signs").unwrap();
        original.palette = Some(palette.clone());
        original.fixed_domain = Some(reuse::FixedDomain {
            size_samples: vec![],
            cuts: vec![],
            categories: vec!["ferry".into(), "track".into()],
        });
        let rows = [Category("track".into()), Category("new".into()), Null];
        let (classes, report) = estimate(&original, &rows, &cancel).unwrap();
        assert_eq!(classes[0].color, palette.stops[0]);
        assert_eq!(classes[1].color, palette.stops[1]);
        assert_eq!(
            (report.counts, report.excluded, report.invalid),
            (vec![0, 1], 2, 1)
        );
        original.reverse = true;
        assert_eq!(
            estimate(&original, &rows, &cancel).unwrap().0[0].color,
            palette.stops[1]
        );
        original.fixed_domain.as_mut().unwrap().categories.reverse();
        assert!(original.validate().is_err());

        let mut saved = spec(Method::Quantile);
        saved.fixed_domain = Some(reuse::FixedDomain {
            size_samples: vec![],
            cuts: vec![1., 10.],
            categories: vec![],
        });
        let diverging = crate::library::ramp("Ice and Rust").unwrap();
        saved.palette = Some(diverging.clone());
        let (classes, report) =
            estimate(&saved, &[Number(1.), Number(10.), Number(99.)], &cancel).unwrap();
        assert_eq!(report.counts, [0, 1, 2]);
        assert_eq!(classes[1].color, diverging.stops[diverging.stops.len() / 2]);
        let fields = [reuse::Field {
            name: "first field".into(),
            data_type: "BIGINT".into(),
            sql: "\"first field\"".into(),
        }];
        let mut request = reuse::Rebind {
            field: "first field".into(),
            denominator: None,
            policy: reuse::ReusePolicy::Recalculate,
        };
        assert!(
            reuse::rebind(saved.clone(), request.clone(), &fields)
                .unwrap()
                .fixed_domain
                .is_none()
        );
        saved.denominator_sql = Some("other".into());
        assert!(reuse::rebind(saved.clone(), request.clone(), &fields).is_err());
        request.denominator = Some("first field".into());
        assert_eq!(
            reuse::rebind(saved, request, &fields)
                .unwrap()
                .denominator_sql,
            Some(fields[0].sql.clone())
        );
    }

    #[test]
    fn ties_outliers_and_missing_observations_are_not_split_or_replaced() {
        use Observation::*;
        let rows = [
            Number(-5.),
            Number(0.),
            Number(0.),
            Number(0.),
            Number(4.),
            Number(5.),
            Number(100.),
            Null,
            Invalid,
            ZeroDenominator,
            NonFinite,
        ];
        let cancel = AtomicBool::default();
        let (classes, s) = estimate(&spec(Method::Quantile), &rows, &cancel).unwrap();
        assert_eq!(classes[0].upper_exclusive, Some(4.));
        assert_eq!(classes[1].lower_inclusive, Some(4.));
        assert_eq!(s.counts, [4, 1, 2]);
        assert_eq!((s.rows, s.excluded, s.negative), (11, 4, 1));
        assert_eq!(s.histogram.iter().sum::<usize>(), 7);
        assert_eq!(
            estimate(&spec(Method::NaturalBreaks), &rows, &cancel)
                .unwrap()
                .1
                .counts,
            [4, 2, 1]
        );
        assert_eq!(
            estimate(&spec(Method::EqualInterval), &rows, &cancel)
                .unwrap()
                .1
                .counts,
            [6, 0, 1]
        );
        let mut manual = spec(Method::Manual);
        manual.breaks = vec![4., 5.];
        assert_eq!(
            estimate(&manual, &rows, &cancel).unwrap().1.counts,
            [4, 1, 2]
        );
        // #430 editorial: the exact 0.2 and 0.4 cuts enter higher classes.
        manual.breaks = vec![0.2, 0.4];
        let editorial = [Number(0.), Number(0.2), Number(0.4), Null, ZeroDenominator];
        let (bins, report) = estimate(&manual, &editorial, &cancel).unwrap();
        assert_eq!(report.counts, [1, 1, 1]);
        assert_eq!(bins[1].lower_inclusive, Some(0.2));
        assert_eq!(bins[1].upper_exclusive, Some(0.4));
        manual.breaks = vec![0., 0.];
        assert!(estimate(&manual, &rows, &cancel).is_err());
        assert!(estimate(&spec(Method::NaturalBreaks), &rows, &AtomicBool::new(true)).is_err());
    }
    #[test]
    fn deterministic_categories_tied_quantiles_and_weighted_breaks() {
        use Observation::*;
        let cancel = AtomicBool::default();
        let mut rows = vec![
            Category("z".into()),
            Category("a".into()),
            Category("z".into()),
        ];
        let a = estimate(&spec(Method::Categorical), &rows, &cancel).unwrap();
        rows.reverse();
        assert_eq!(
            a,
            estimate(&spec(Method::Categorical), &rows, &cancel).unwrap()
        );
        assert_eq!(a.0[0].category.as_deref(), Some("a"));
        assert_eq!(a.1.counts, [1, 2]);
        let ties = vec![Number(4.); 12];
        for method in [
            Method::NaturalBreaks,
            Method::Quantile,
            Method::EqualInterval,
        ] {
            assert_eq!(
                estimate(&spec(method), &ties, &cancel).unwrap().1.counts,
                [12]
            );
        }
        let mut weighted = vec![Number(5.); 100];
        weighted.extend([Number(-50.), Number(0.), Number(6.), Number(90.)]);
        assert_eq!(
            estimate(&spec(Method::NaturalBreaks), &weighted, &cancel)
                .unwrap()
                .1
                .counts,
            [1, 102, 1]
        );
        assert!(estimate(&spec(Method::Quantile), &[], &cancel).is_err());
    }
}

#[cfg(test)]
mod persistence {
    use super::*;
    use crate::{
        Crs, Layer, Project, VectorSource, VectorStyle,
        command::{History, SetStyle},
    };

    #[test]
    fn nested_thematic_bindings_require_a_preserving_reader_and_survive_history() {
        let spec:ThematicSpec=serde_json::from_value(serde_json::json!({"value_sql":"n","method":"quantile","classes":3,"units":"","low":"#abc","high":"#123","null_color":"#ccc","invalid_color":"#404040"})).unwrap();
        let (classes, summary) =
            estimate(&spec, &[Observation::Number(4.)], &AtomicBool::default()).unwrap();
        let original = VectorStyle::default_polygon();
        let binding = Binding {
            algorithm_version: VERSION,
            sizes: None,
            break_policy: BreakPolicy::Fixed,
            input_revision: 0,
            spec,
            density: None,
            classes,
            summary,
            template: original.rules[0].clone(),
        };
        binding.validate().unwrap();
        let mut wrong = binding.clone();
        wrong.summary.histogram[0] += 1;
        assert!(wrong.validate().is_err());
        wrong = binding.clone();
        wrong.classes[0].id = "unstable".into();
        assert!(wrong.validate().is_err());
        let layer = Layer::vector(
            "People",
            VectorSource::Table {
                table: "t".into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            original.clone(),
        );
        let id = layer.id;
        let mut project = Project::new("Classification");
        project.layers.push(Layer::group("Topics", vec![layer]));
        let mut history = History::new();
        let mut style = original.clone();
        style.rules = vec![binding.template.clone(); 3];
        history
            .execute(
                &mut project,
                Box::new(SetStyle::for_classification(
                    id,
                    style,
                    Some(Box::new(binding.clone())),
                )),
            )
            .unwrap();
        let json = project.to_json().unwrap();
        let reopened = Project::from_json(&json).unwrap();
        assert_eq!(reopened.schema_version, 23);
        assert_eq!(
            reopened.layer(id).unwrap().thematic.as_deref(),
            Some(&binding)
        );
        let mut wire: serde_json::Value = serde_json::from_str(&json).unwrap();
        let schema = crate::schema::project();
        let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
        assert!(validator.is_valid(&wire));
        wire["schema_version"] = serde_json::json!(6);
        assert!(!validator.is_valid(&wire));
        assert!(Project::from_json(&wire.to_string()).is_err());
        assert!(
            history
                .execute(&mut project, Box::new(SetStyle::new(id, original)))
                .is_err()
        );
        history.undo(&mut project).unwrap();
        assert_eq!(project.schema_version, crate::BASE_SCHEMA_VERSION);
        assert!(project.layer(id).unwrap().thematic.is_none());
        history.redo(&mut project).unwrap();
        assert_eq!(
            project.layer(id).unwrap().thematic.as_deref(),
            Some(&binding)
        );
    }
}
